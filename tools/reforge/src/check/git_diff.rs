use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::fs_util::{dir_of_path, resolve_best_effort};

mod collect;
mod git_cmd;
mod parser;
mod paths;
mod revisions;

pub(super) use collect::collect_diff_scope;
pub(crate) use git_cmd::{git_status_porcelain, try_resolve_git_root};
pub(in crate::check) use paths::normalize_rel_path;
use paths::{map_get_platform, path_is_under_dir, set_contains_platform};
pub(in crate::check) use revisions::ConfigRevisions;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LineRange {
    pub(super) start: usize,
    pub(super) end: usize,
}

impl LineRange {
    pub(super) fn contains(&self, line: usize) -> bool {
        line >= self.start && line <= self.end
    }

    pub(super) fn overlaps_span(&self, start: usize, end: usize, margin: usize) -> bool {
        self.start <= end.saturating_add(margin) && self.end >= start.saturating_sub(margin)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RemovedLine {
    pub(super) old_line: usize,
    pub(super) new_anchor: usize,
    pub(super) hunk_index: usize,
    pub(super) text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChangedFile {
    pub(super) path: String,
    pub(super) renamed_from: Option<String>,
    pub(super) renamed_from_outside_scan: Option<String>,
    pub(super) is_new: bool,
    pub(super) is_deleted: bool,
    pub(super) net_lines: isize,
    pub(super) ranges: Vec<LineRange>,
    pub(super) added_lines: Vec<(usize, String)>,
    pub(super) removed_lines: Vec<RemovedLine>,
    pub(super) has_hunk_data: bool,
}

impl ChangedFile {
    pub(super) fn empty(path: String, is_new: bool) -> Self {
        Self {
            path,
            renamed_from: None,
            renamed_from_outside_scan: None,
            is_new,
            is_deleted: false,
            net_lines: 0,
            ranges: Vec::new(),
            added_lines: Vec::new(),
            removed_lines: Vec::new(),
            has_hunk_data: false,
        }
    }

    pub(super) fn rename_source_path(&self) -> Option<&str> {
        self.renamed_from
            .as_deref()
            .or(self.renamed_from_outside_scan.as_deref())
    }

    pub(super) fn touches_span(&self, start: usize, end: usize, margin: usize) -> bool {
        self.is_new
            || !self.has_hunk_data
            || self
                .ranges
                .iter()
                .any(|range| range.overlaps_span(start, end, margin))
    }
}

/// Split a source buffer into 1-based indexable lines (stripping any trailing `\r`).
pub(super) fn split_source_lines(source: &str) -> Vec<&str> {
    source
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// Project 1-based added line numbers onto a pre-stripped full source buffer.
pub(super) fn slice_added_lines_from_source(
    source: &str,
    added_lines: &[(usize, String)],
) -> Vec<(usize, String)> {
    let lines = split_source_lines(source);
    added_lines
        .iter()
        .filter_map(|(line_no, _)| {
            lines
                .get(line_no.saturating_sub(1))
                .map(|line| (*line_no, (*line).to_string()))
        })
        .collect()
}

/// Slice a contiguous 1-based line range `[start_line, start_line + line_count)` from `lines`.
pub(super) fn slice_line_range(
    lines: &[&str],
    start_line: usize,
    line_count: usize,
) -> Option<String> {
    let start_idx = start_line.saturating_sub(1);
    let end_idx = (start_idx + line_count).min(lines.len());
    (start_idx < end_idx).then(|| lines[start_idx..end_idx].join("\n"))
}

/// Group contiguous 1-based added diff lines into `(start_line, joined_text)` chunks.
pub(super) fn group_contiguous_added(lines: &[(usize, String)]) -> Vec<(usize, String)> {
    let mut groups: Vec<(usize, String)> = Vec::new();
    let mut prev_line: Option<usize> = None;
    for (line_no, text) in lines {
        let contiguous = prev_line.is_some_and(|prev| *line_no == prev + 1);
        if contiguous && let Some((_, chunk)) = groups.last_mut() {
            chunk.push('\n');
            chunk.push_str(text);
        } else {
            groups.push((*line_no, text.clone()));
        }
        prev_line = Some(*line_no);
    }
    groups
}

/// Group contiguous removed diff lines within the same hunk into `(start_old_line, joined_text)` chunks.
pub(super) fn group_removed_hunks_with_start(lines: &[RemovedLine]) -> Vec<(usize, String)> {
    let mut groups: Vec<(usize, String)> = Vec::new();
    let mut prev: Option<(usize, usize)> = None;
    for line in lines {
        let same_hunk = prev.is_some_and(|(hunk_idx, old_line)| {
            line.hunk_index == hunk_idx && line.old_line == old_line + 1
        });
        if same_hunk && let Some((_, chunk)) = groups.last_mut() {
            chunk.push('\n');
            chunk.push_str(&line.text);
        } else {
            groups.push((line.old_line, line.text.clone()));
        }
        prev = Some((line.hunk_index, line.old_line));
    }
    groups
}

pub(super) fn line_in_spans(line: usize, spans: &[(usize, usize)]) -> bool {
    spans
        .iter()
        .any(|&(start, end)| line >= start && line <= end)
}

pub(super) fn span_overlaps_any(start: usize, end: usize, spans: &[(usize, usize)]) -> bool {
    spans.iter().any(|&(s, e)| start <= e && end >= s)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::check) enum DiffSource {
    #[default]
    None,
    WorkingTree {
        git_root: PathBuf,
        has_head: bool,
    },
    Staged {
        git_root: PathBuf,
        has_head: bool,
    },
    DiffRef {
        git_root: PathBuf,
        reference: String,
    },
    ExplicitFiles {
        git_root: Option<PathBuf>,
        has_head: bool,
    },
}

impl DiffSource {
    pub(in crate::check) fn git_root(&self) -> Option<&Path> {
        match self {
            Self::WorkingTree { git_root, .. }
            | Self::Staged { git_root, .. }
            | Self::DiffRef { git_root, .. } => Some(git_root.as_path()),
            Self::ExplicitFiles { git_root, .. } => git_root.as_deref(),
            Self::None => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct DiffScope {
    pub(super) source_label: String,
    pub(super) diff_source: DiffSource,
    pub(super) scan_root: Option<PathBuf>,
    scan_relative: String,
    pub(super) files: BTreeMap<String, ChangedFile>,
    symlink_paths: BTreeSet<String>,
    merge_base_cache: RefCell<Option<Option<String>>>,
    target_text_cache: RefCell<BTreeMap<String, Option<String>>>,
    base_text_cache: RefCell<BTreeMap<String, Option<String>>>,
    config_target_cache: RefCell<BTreeMap<String, Option<String>>>,
}

impl DiffScope {
    #[cfg(test)]
    pub(super) fn for_test(
        source_label: impl Into<String>,
        diff_source: DiffSource,
        scan_root: Option<PathBuf>,
        files: BTreeMap<String, ChangedFile>,
    ) -> Self {
        Self {
            source_label: source_label.into(),
            diff_source,
            scan_root,
            files,
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(super) fn for_test_files(files: BTreeMap<String, ChangedFile>) -> Self {
        Self::for_test("working-tree", DiffSource::None, None, files)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub(super) fn contains_path(&self, path: &str) -> bool {
        self.get(path).is_some()
    }

    pub(super) fn get(&self, path: &str) -> Option<&ChangedFile> {
        let normalized = normalize_rel_path(path);
        map_get_platform(&self.files, &normalized)
    }

    pub(super) fn changed_paths(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    pub(super) fn effective_root(&self, target_root: &Path) -> PathBuf {
        self.scan_root
            .clone()
            .unwrap_or_else(|| dir_of_path(&resolve_best_effort(target_root)).to_path_buf())
    }

    pub(super) fn has_file_in_dir(
        &self,
        dir_path: &str,
        pred: impl Fn(&ChangedFile) -> bool,
    ) -> bool {
        self.files
            .values()
            .any(|file| pred(file) && path_is_under_dir(&file.path, dir_path))
    }

    pub(super) fn is_symlink_path(&self, normalized: &str) -> bool {
        set_contains_platform(&self.symlink_paths, normalized)
    }
}

#[cfg(test)]
mod tests;
