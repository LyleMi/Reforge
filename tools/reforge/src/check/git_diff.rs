use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

mod parser;
mod paths;

use parser::parse_unified_diff;
pub(super) use paths::normalize_rel_path;
pub(crate) use paths::{
    canonicalize_clean, git_status_porcelain, resolve_best_effort, strip_verbatim_prefix,
    try_resolve_git_root,
};
use paths::{
    git_has_head, git_merge_base, git_object_exists, git_show, join_scan_relative,
    normalize_explicit_path, relative_to_base, resolve_git_root, run_git_scoped,
    run_git_with_paths, strip_scan_prefix,
};

pub(crate) struct ConfigRevisions {
    pub(crate) old_text: Option<String>,
    pub(crate) new_text: Option<String>,
    pub(crate) git_rel: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LineRange {
    pub(super) start: usize,
    pub(super) end: usize,
}

impl LineRange {
    pub(super) fn overlaps_span(&self, start: usize, end: usize, margin: usize) -> bool {
        let low = start.saturating_sub(margin);
        let high = end.saturating_add(margin);
        self.start <= high && self.end >= low
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChangedFile {
    pub(super) path: String,
    pub(super) renamed_from: Option<String>,
    pub(super) is_new: bool,
    pub(super) is_deleted: bool,
    pub(super) net_lines: isize,
    pub(super) ranges: Vec<LineRange>,
    pub(super) added_lines: Vec<(usize, String)>,
    pub(super) removed_lines: Vec<(usize, String)>,
    pub(super) has_hunk_data: bool,
}

impl ChangedFile {
    pub(super) fn empty(path: String, is_new: bool) -> Self {
        Self {
            path,
            renamed_from: None,
            is_new,
            is_deleted: false,
            net_lines: 0,
            ranges: Vec::new(),
            added_lines: Vec::new(),
            removed_lines: Vec::new(),
            has_hunk_data: false,
        }
    }

    pub(super) fn touches_span(&self, start: usize, end: usize, margin: usize) -> bool {
        if self.is_new || !self.has_hunk_data {
            return true;
        }
        self.ranges
            .iter()
            .any(|range| range.overlaps_span(start, end, margin))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum DiffSource {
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
    pub(crate) fn git_root(&self) -> Option<&Path> {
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
    pub(super) files: BTreeMap<String, ChangedFile>,
}

impl DiffScope {
    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub(super) fn contains_path(&self, path: &str) -> bool {
        self.files.contains_key(&normalize_rel_path(path))
    }

    pub(super) fn get(&self, path: &str) -> Option<&ChangedFile> {
        self.files.get(&normalize_rel_path(path))
    }

    pub(super) fn changed_paths(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    pub(super) fn has_file_in_dir(&self, dir_path: &str, new_only: bool) -> bool {
        let dir = normalize_rel_path(dir_path);
        self.files.values().any(|file| {
            (!new_only || file.is_new)
                && (dir == "."
                    || dir.is_empty()
                    || file.path.starts_with(&format!("{dir}/"))
                    || file.path == dir)
        })
    }

    pub(super) fn has_new_file_in_dir(&self, dir_path: &str) -> bool {
        self.has_file_in_dir(dir_path, true)
    }

    pub(super) fn has_unhunked_file_in_dir(&self, dir_path: &str) -> bool {
        let dir = normalize_rel_path(dir_path);
        self.files.values().any(|file| {
            !file.has_hunk_data
                && (dir == "."
                    || dir.is_empty()
                    || file.path.starts_with(&format!("{dir}/"))
                    || file.path == dir)
        })
    }

    pub(super) fn uses_git_target_tree(&self) -> bool {
        match &self.diff_source {
            DiffSource::Staged { .. } => true,
            DiffSource::DiffRef { reference, .. } => {
                reference.contains("...") || reference.contains("..")
            }
            _ => false,
        }
    }

    pub(super) fn target_source_overrides(&self) -> BTreeMap<PathBuf, Option<String>> {
        if !self.uses_git_target_tree() {
            return BTreeMap::new();
        }
        let Some(scan_root) = self.scan_root.as_deref() else {
            return BTreeMap::new();
        };
        let mut overrides = BTreeMap::new();
        for (rel, changed) in &self.files {
            if let Some(old_rel) = changed.renamed_from.as_deref()
                && !self.files.contains_key(old_rel)
            {
                overrides.insert(scan_root.join(old_rel), None);
            }
            let abs = scan_root.join(rel);
            if changed.is_deleted {
                overrides.insert(abs, None);
            } else {
                overrides.insert(abs, self.read_target_file(rel));
            }
        }
        overrides
    }

    pub(super) fn read_target_file(&self, rel_path: &str) -> Option<String> {
        let normalized = normalize_rel_path(rel_path);
        let git_rel = |git_root: &Path| {
            let scan_relative = self
                .scan_root
                .as_deref()
                .map(|root| relative_to_base(root, git_root))
                .unwrap_or_default();
            join_scan_relative(&scan_relative, &normalized)
        };
        match &self.diff_source {
            DiffSource::Staged { git_root, .. } => {
                git_show(git_root, &format!(":{}", git_rel(git_root)))
            }
            DiffSource::DiffRef {
                git_root,
                reference,
            } => {
                if let Some((_, right)) = reference
                    .split_once("...")
                    .or_else(|| reference.split_once(".."))
                {
                    let right = if right.is_empty() { "HEAD" } else { right };
                    return git_show(git_root, &format!("{right}:{}", git_rel(git_root)));
                }
                self.scan_root
                    .as_deref()
                    .and_then(|root| std::fs::read_to_string(root.join(&normalized)).ok())
            }
            DiffSource::WorkingTree { .. }
            | DiffSource::ExplicitFiles { .. }
            | DiffSource::None => self
                .scan_root
                .as_deref()
                .and_then(|root| std::fs::read_to_string(root.join(&normalized)).ok()),
        }
    }
}

fn read_numbered_lines(path: &Path) -> Vec<(usize, String)> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .enumerate()
        .map(|(idx, line)| (idx + 1, line.to_string()))
        .collect()
}

struct GitDiffPlan<'a> {
    label: String,
    args: Vec<&'a str>,
    include_untracked: bool,
    include_unborn_unstaged: bool,
}

fn validate_diff_ref(reference: &str) -> Result<()> {
    let trimmed = reference.trim();
    if trimmed.is_empty() {
        bail!("--diff reference must not be empty");
    }
    if trimmed.starts_with('-') {
        bail!("invalid --diff reference `{reference}`: revision references cannot start with `-`");
    }
    Ok(())
}

fn select_git_diff_plan<'a>(
    has_head: bool,
    diff_ref: Option<&'a str>,
    staged: bool,
) -> Result<GitDiffPlan<'a>> {
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--unified=0",
        "--no-color",
        "--diff-filter=ACMRD",
    ];
    if staged {
        args.insert(1, "--cached");
        return Ok(GitDiffPlan {
            label: "staged".to_string(),
            args,
            include_untracked: false,
            include_unborn_unstaged: false,
        });
    }
    if let Some(reference) = diff_ref {
        validate_diff_ref(reference)?;
        args.push("--end-of-options");
        args.push(reference);
        return Ok(GitDiffPlan {
            label: format!("diff:{reference}"),
            args,
            include_untracked: false,
            include_unborn_unstaged: false,
        });
    }
    if has_head {
        args.push("--end-of-options");
        args.push("HEAD");
        Ok(GitDiffPlan {
            label: "working-tree".to_string(),
            args,
            include_untracked: true,
            include_unborn_unstaged: false,
        })
    } else {
        args.insert(1, "--cached");
        Ok(GitDiffPlan {
            label: "working-tree".to_string(),
            args,
            include_untracked: true,
            include_unborn_unstaged: true,
        })
    }
}

pub(super) fn collect_diff_scope(
    root: &Path,
    diff_ref: Option<&str>,
    staged: bool,
    explicit_files: &[PathBuf],
) -> Result<DiffScope> {
    if !explicit_files.is_empty() {
        return collect_explicit_files(root, explicit_files);
    }
    let canonical_root = canonicalize_clean(root)
        .with_context(|| format!("failed to resolve target path {}", root.display()))?;
    let scan_base = if canonical_root.is_file() {
        canonical_root
            .parent()
            .unwrap_or(&canonical_root)
            .to_path_buf()
    } else {
        canonical_root.clone()
    };
    let git_root = resolve_git_root(&canonical_root)?;
    let scan_relative = relative_to_base(&canonical_root, &git_root);
    let has_head = git_has_head(&git_root)?;
    let plan = select_git_diff_plan(has_head, diff_ref, staged)?;
    let diff_source = if staged {
        DiffSource::Staged {
            git_root: git_root.clone(),
            has_head,
        }
    } else if let Some(reference) = diff_ref {
        DiffSource::DiffRef {
            git_root: git_root.clone(),
            reference: reference.to_string(),
        }
    } else {
        DiffSource::WorkingTree {
            git_root: git_root.clone(),
            has_head,
        }
    };

    let diff_text = run_git_scoped(&git_root, &plan.args, &scan_relative)?;
    let mut files = parse_unified_diff(&diff_text, &scan_relative);
    if plan.include_unborn_unstaged {
        merge_unborn_unstaged_edits(&git_root, &scan_base, &scan_relative, &mut files)?;
    }
    if plan.include_untracked {
        append_untracked_files(&git_root, &scan_base, &scan_relative, &mut files)?;
    }

    Ok(DiffScope {
        source_label: plan.label,
        diff_source,
        scan_root: Some(scan_base),
        files,
    })
}

fn merge_unborn_unstaged_edits(
    git_root: &Path,
    canonical_root: &Path,
    scan_relative: &str,
    files: &mut BTreeMap<String, ChangedFile>,
) -> Result<()> {
    let unstaged_text = run_git_scoped(
        git_root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--unified=0",
            "--no-color",
            "--diff-filter=ACMRD",
        ],
        scan_relative,
    )?;
    let unstaged = parse_unified_diff(&unstaged_text, scan_relative);
    for (rel, unstaged_file) in unstaged {
        if unstaged_file.is_deleted {
            files.remove(&rel);
            continue;
        }
        let abs_path = canonical_root.join(&rel);
        if abs_path.is_file() {
            files.insert(rel.clone(), new_untracked_changed_file(rel, &abs_path));
        }
    }
    Ok(())
}

fn append_untracked_files(
    git_root: &Path,
    canonical_root: &Path,
    scan_relative: &str,
    files: &mut BTreeMap<String, ChangedFile>,
) -> Result<()> {
    let untracked_text = run_git_scoped(
        git_root,
        &["ls-files", "-z", "--others", "--exclude-standard"],
        scan_relative,
    )?;
    for entry in untracked_text
        .split('\0')
        .filter(|entry| !entry.is_empty())
    {
        if let Some(rel) = strip_scan_prefix(entry, scan_relative) {
            let abs_path = canonical_root.join(&rel);
            files
                .entry(rel.clone())
                .or_insert_with(|| new_untracked_changed_file(rel, &abs_path));
        }
    }
    Ok(())
}

fn new_untracked_changed_file(rel: String, abs_path: &Path) -> ChangedFile {
    let added_lines = read_numbered_lines(abs_path);
    let line_count = added_lines.len() as isize;
    ChangedFile {
        path: rel,
        renamed_from: None,
        is_new: true,
        is_deleted: false,
        net_lines: line_count,
        ranges: vec![LineRange {
            start: 1,
            end: (line_count.max(1)) as usize,
        }],
        added_lines,
        removed_lines: Vec::new(),
        has_hunk_data: true,
    }
}

fn collect_explicit_files(root: &Path, explicit_files: &[PathBuf]) -> Result<DiffScope> {
    let canonical_root = canonicalize_clean(root)
        .with_context(|| format!("failed to resolve target path {}", root.display()))?;
    let scan_base = if canonical_root.is_file() {
        canonical_root
            .parent()
            .unwrap_or(&canonical_root)
            .to_path_buf()
    } else {
        canonical_root.clone()
    };
    let mut rels = Vec::new();
    for raw in explicit_files {
        let rel = normalize_explicit_path(&scan_base, raw)?;
        if !rel.is_empty() && !rels.contains(&rel) {
            rels.push(rel);
        }
    }
    let git_root = try_resolve_git_root(&scan_base)?;
    let has_head = match git_root.as_deref() {
        Some(root) => git_has_head(root)?,
        None => false,
    };
    let files = if let Some(git_root) = git_root.as_deref().filter(|_| has_head) {
        collect_explicit_files_with_git(git_root, &scan_base, &rels)?
    } else if git_root.is_some() {
        collect_explicit_files_unborn(&scan_base, &rels)
    } else {
        rels.into_iter()
            .map(|rel| (rel.clone(), ChangedFile::empty(rel, false)))
            .collect()
    };
    Ok(DiffScope {
        source_label: "explicit-files".to_string(),
        diff_source: DiffSource::ExplicitFiles { git_root, has_head },
        scan_root: Some(scan_base),
        files,
    })
}

fn collect_explicit_files_unborn(
    canonical_root: &Path,
    rels: &[String],
) -> BTreeMap<String, ChangedFile> {
    rels.iter()
        .map(|rel| {
            let abs_path = canonical_root.join(rel);
            let entry = if abs_path.is_file() {
                new_untracked_changed_file(rel.clone(), &abs_path)
            } else {
                ChangedFile::empty(rel.clone(), false)
            };
            (rel.clone(), entry)
        })
        .collect()
}

fn collect_explicit_files_with_git(
    git_root: &Path,
    canonical_root: &Path,
    rels: &[String],
) -> Result<BTreeMap<String, ChangedFile>> {
    let scan_relative = relative_to_base(canonical_root, git_root);
    let git_rels: Vec<String> = rels
        .iter()
        .map(|rel| join_scan_relative(&scan_relative, rel))
        .collect();
    let path_refs: Vec<&str> = git_rels.iter().map(String::as_str).collect();
    let diff_text = run_git_with_paths(
        git_root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--unified=0",
            "--no-color",
            "--diff-filter=ACMRD",
            "--end-of-options",
            "HEAD",
        ],
        &path_refs,
    )?;
    let mut diff_files = parse_unified_diff(&diff_text, &scan_relative);

    let mut files = BTreeMap::new();
    for (rel, git_rel) in rels.iter().zip(&git_rels) {
        let entry =
            resolve_explicit_git_entry(git_root, canonical_root, rel, git_rel, &mut diff_files)?;
        files.insert(rel.clone(), entry);
    }
    Ok(files)
}

fn resolve_explicit_git_entry(
    git_root: &Path,
    canonical_root: &Path,
    rel: &str,
    git_rel: &str,
    diff_files: &mut BTreeMap<String, ChangedFile>,
) -> Result<ChangedFile> {
    if let Some(changed) = diff_files.remove(rel) {
        return Ok(changed);
    }
    if git_object_exists(git_root, &format!("HEAD:{git_rel}"))? {
        return Ok(ChangedFile::empty(rel.to_string(), false));
    }
    let abs_path = canonical_root.join(rel);
    if abs_path.is_file() {
        return Ok(new_untracked_changed_file(rel.to_string(), &abs_path));
    }
    Ok(ChangedFile::empty(rel.to_string(), false))
}

pub(crate) fn read_config_revisions(
    source: &DiffSource,
    config_path: &Path,
) -> Option<ConfigRevisions> {
    let git_root = reforge_engine::api::strip_verbatim_prefix(source.git_root()?);
    let resolved_cfg = resolve_best_effort(config_path);
    let git_rel = normalize_rel_path(&resolved_cfg.strip_prefix(&git_root).ok()?.to_string_lossy());
    let (old_text, new_text) = match source {
        DiffSource::WorkingTree { has_head, .. } | DiffSource::ExplicitFiles { has_head, .. } => (
            has_head
                .then(|| git_show(&git_root, &format!("HEAD:{git_rel}")))
                .flatten(),
            std::fs::read_to_string(&resolved_cfg).ok(),
        ),
        DiffSource::Staged { has_head, .. } => (
            has_head
                .then(|| git_show(&git_root, &format!("HEAD:{git_rel}")))
                .flatten(),
            git_show(&git_root, &format!(":{git_rel}")),
        ),
        DiffSource::DiffRef { reference, .. } => {
            read_diff_ref_revisions(&git_root, reference, &git_rel, &resolved_cfg)
        }
        DiffSource::None => return None,
    };
    Some(ConfigRevisions {
        old_text,
        new_text,
        git_rel,
    })
}

fn read_diff_ref_revisions(
    git_root: &Path,
    reference: &str,
    git_rel: &str,
    resolved_cfg: &Path,
) -> (Option<String>, Option<String>) {
    if let Some((left, right)) = reference.split_once("...") {
        let left = if left.is_empty() { "HEAD" } else { left };
        let right = if right.is_empty() { "HEAD" } else { right };
        let base = git_merge_base(git_root, left, right).unwrap_or_else(|| left.to_string());
        return (
            git_show(git_root, &format!("{base}:{git_rel}")),
            git_show(git_root, &format!("{right}:{git_rel}")),
        );
    }
    if let Some((left, right)) = reference.split_once("..") {
        let left = if left.is_empty() { "HEAD" } else { left };
        let right = if right.is_empty() { "HEAD" } else { right };
        return (
            git_show(git_root, &format!("{left}:{git_rel}")),
            git_show(git_root, &format!("{right}:{git_rel}")),
        );
    }
    (
        git_show(git_root, &format!("{reference}:{git_rel}")),
        std::fs::read_to_string(resolved_cfg).ok(),
    )
}
