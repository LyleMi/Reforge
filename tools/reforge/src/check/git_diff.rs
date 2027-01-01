use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use reforge_engine::api::{resolve_scan_root, strip_verbatim_prefix};

use crate::dir_of_path;

mod parser;
mod paths;

use parser::parse_unified_diff_with_symlinks;
pub(in crate::check) use paths::{
    ancestor_config_paths, is_test_or_fixture_path, normalize_rel_path, paths_equal_platform,
};
use paths::{
    decode_text_bytes, git_blob_exists, git_cat_file_batch_blobs, git_entry_is_symlink,
    git_has_head, git_merge_base, git_object_type, git_show_single_blob, join_scan_relative,
    normalize_explicit_path, path_is_under_dir, read_file_bytes, relative_to_base,
    resolve_git_root, run_git_scoped, run_git_with_paths, strip_scan_prefix,
};
pub(crate) use paths::{
    git_status_porcelain, resolve_best_effort, strip_base_prefix, try_resolve_git_root,
};

const GIT_DIFF_BASE_ARGS: &[&str] = &[
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--ignore-submodules=all",
    "--unified=0",
    "--no-color",
    "--diff-filter=ACMRDT",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffRefSpec<'a> {
    TripleDot { left: &'a str, right: &'a str },
    DoubleDot { left: &'a str, right: &'a str },
    Single(&'a str),
}

fn parse_diff_ref_spec(reference: &str) -> DiffRefSpec<'_> {
    fn default_head(s: &str) -> &str {
        if s.is_empty() { "HEAD" } else { s }
    }
    if let Some((left, right)) = reference.split_once("...") {
        DiffRefSpec::TripleDot {
            left: default_head(left),
            right: default_head(right),
        }
    } else if let Some((left, right)) = reference.split_once("..") {
        DiffRefSpec::DoubleDot {
            left: default_head(left),
            right: default_head(right),
        }
    } else {
        DiffRefSpec::Single(reference)
    }
}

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
    pub(super) symlink_paths: BTreeSet<String>,
    pub(super) merge_base_cache: RefCell<Option<Option<String>>>,
    pub(super) target_text_cache: RefCell<BTreeMap<String, Option<String>>>,
    pub(super) base_text_cache: RefCell<BTreeMap<String, Option<String>>>,
    pub(super) config_target_cache: RefCell<BTreeMap<String, Option<String>>>,
}

impl DiffScope {
    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub(super) fn contains_path(&self, path: &str) -> bool {
        self.get(path).is_some()
    }

    pub(super) fn get(&self, path: &str) -> Option<&ChangedFile> {
        let normalized = normalize_rel_path(path);
        self.files.get(&normalized).or_else(|| {
            cfg!(windows)
                .then(|| {
                    self.files
                        .iter()
                        .find(|(k, _)| paths_equal_platform(k, &normalized))
                        .map(|(_, v)| v)
                })
                .flatten()
        })
    }

    pub(super) fn changed_paths(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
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

    fn git_target_tree_rev(&self) -> Option<(&Path, &str)> {
        match &self.diff_source {
            DiffSource::Staged { git_root, .. } => Some((git_root.as_path(), "")),
            DiffSource::DiffRef {
                git_root,
                reference,
            } => match parse_diff_ref_spec(reference) {
                DiffRefSpec::TripleDot { right, .. } | DiffRefSpec::DoubleDot { right, .. } => {
                    Some((git_root.as_path(), right))
                }
                DiffRefSpec::Single(_) => None,
            },
            _ => None,
        }
    }

    pub(super) fn uses_git_target_tree(&self) -> bool {
        self.git_target_tree_rev().is_some()
    }

    fn git_rel_for(&self, git_root: &Path, normalized_rel: &str) -> String {
        let scan_relative = self
            .scan_root
            .as_deref()
            .map(|root| relative_to_base(root, git_root))
            .unwrap_or_default();
        join_scan_relative(&scan_relative, normalized_rel)
    }

    fn is_symlink_path(&self, normalized: &str) -> bool {
        self.symlink_paths.contains(normalized)
            || (cfg!(windows)
                && self
                    .symlink_paths
                    .iter()
                    .any(|path| paths_equal_platform(path, normalized)))
    }

    pub(super) fn target_source_overrides(&self) -> Result<BTreeMap<PathBuf, Option<Vec<u8>>>> {
        let (Some((git_root, rev)), Some(scan_root)) =
            (self.git_target_tree_rev(), self.scan_root.as_deref())
        else {
            return Ok(BTreeMap::new());
        };
        let mut overrides = BTreeMap::new();
        let mut pending = Vec::new();
        for (rel, changed) in &self.files {
            if let Some(old_rel) = changed
                .renamed_from
                .as_deref()
                .filter(|r| !self.files.contains_key(*r))
            {
                overrides.insert(scan_root.join(old_rel), None);
            }
            let norm = normalize_rel_path(rel);
            let abs = scan_root.join(rel);
            let git_rel = self.git_rel_for(git_root, &norm);
            let renamed_sym = changed.rename_source_path().is_some()
                && !changed.has_hunk_data
                && git_entry_is_symlink(git_root, rev, &git_rel)?;
            if changed.is_deleted || self.is_symlink_path(&norm) || renamed_sym {
                overrides.insert(abs, None);
                self.target_text_cache.borrow_mut().insert(norm, None);
            } else {
                pending.push((norm, abs, format!("{rev}:{git_rel}")));
            }
        }
        for sym in &self.symlink_paths {
            overrides.entry(scan_root.join(sym)).or_insert(None);
            self.target_text_cache
                .borrow_mut()
                .entry(normalize_rel_path(sym))
                .or_insert(None);
        }
        if !pending.is_empty() {
            let specs: Vec<String> = pending.iter().map(|(_, _, spec)| spec.clone()).collect();
            let mut cache = self.target_text_cache.borrow_mut();
            for ((norm, abs, _), bytes) in pending
                .into_iter()
                .zip(git_cat_file_batch_blobs(git_root, &specs)?)
            {
                cache.insert(norm, bytes.as_deref().and_then(decode_text_bytes));
                overrides.insert(abs, bytes);
            }
        }
        append_workspace_isolation_overrides(git_root, scan_root, rev, &mut overrides)?;
        Ok(overrides)
    }

    pub(super) fn read_target_file(&self, rel_path: &str) -> Result<Option<String>> {
        let norm = normalize_rel_path(rel_path);
        if let Some(cached) = self.target_text_cache.borrow().get(&norm) {
            return Ok(cached.clone());
        }
        let text = self
            .read_target_bytes(&norm)?
            .and_then(|bytes| decode_text_bytes(&bytes));
        self.target_text_cache
            .borrow_mut()
            .insert(norm, text.clone());
        Ok(text)
    }

    pub(super) fn read_base_file(&self, rel_path: &str) -> Result<Option<String>> {
        let Some(git_root) = self.diff_source.git_root() else {
            return Ok(None);
        };
        let git_rel = self.git_rel_for(git_root, &normalize_rel_path(rel_path));
        self.read_base_text_for_git_rel(&git_rel)
    }

    pub(super) fn read_base_file_for(&self, file: &ChangedFile) -> Result<Option<String>> {
        if let Some(outside) = file.renamed_from_outside_scan.as_deref() {
            return self.read_base_text_for_git_rel(outside);
        }
        self.read_base_file(file.renamed_from.as_deref().unwrap_or(&file.path))
    }

    fn read_base_text_for_git_rel(&self, git_rel: &str) -> Result<Option<String>> {
        let key = normalize_rel_path(git_rel);
        if let Some(cached) = self.base_text_cache.borrow().get(&key) {
            return Ok(cached.clone());
        }
        let text = self
            .read_base_bytes_for_git_rel(&key)?
            .and_then(|bytes| decode_text_bytes(&bytes));
        self.base_text_cache.borrow_mut().insert(key, text.clone());
        Ok(text)
    }

    fn read_target_bytes(&self, normalized: &str) -> Result<Option<Vec<u8>>> {
        if self.is_symlink_path(normalized) {
            return Ok(None);
        }
        if let Some((git_root, rev)) = self.git_target_tree_rev() {
            return git_show_single_blob(
                git_root,
                &format!("{rev}:{}", self.git_rel_for(git_root, normalized)),
            );
        }
        let Some(root) = self.scan_root.as_deref() else {
            return Ok(None);
        };
        read_regular_file_bytes(&root.join(normalized))
    }

    fn git_base_tree_rev(&self) -> Result<Option<(&Path, String)>> {
        match &self.diff_source {
            DiffSource::WorkingTree { git_root, has_head }
            | DiffSource::Staged { git_root, has_head }
            | DiffSource::ExplicitFiles {
                git_root: Some(git_root),
                has_head,
            } => Ok(has_head.then(|| (git_root.as_path(), "HEAD".to_string()))),
            DiffSource::DiffRef {
                git_root,
                reference,
            } => {
                let rev = match parse_diff_ref_spec(reference) {
                    DiffRefSpec::TripleDot { left, right } => {
                        if self.merge_base_cache.borrow().is_none() {
                            *self.merge_base_cache.borrow_mut() =
                                Some(git_merge_base(git_root, left, right)?);
                        }
                        self.merge_base_cache
                            .borrow()
                            .as_ref()
                            .and_then(Clone::clone)
                            .unwrap_or_else(|| left.to_string())
                    }
                    DiffRefSpec::DoubleDot { left, .. } | DiffRefSpec::Single(left) => {
                        left.to_string()
                    }
                };
                Ok(Some((git_root.as_path(), rev)))
            }
            DiffSource::ExplicitFiles { git_root: None, .. } | DiffSource::None => Ok(None),
        }
    }

    fn read_base_bytes_for_git_rel(&self, git_rel: &str) -> Result<Option<Vec<u8>>> {
        let Some((git_root, rev)) = self.git_base_tree_rev()? else {
            return Ok(None);
        };
        if git_entry_is_symlink(git_root, &rev, git_rel)? {
            return Ok(None);
        }
        git_show_single_blob(git_root, &format!("{rev}:{git_rel}"))
    }

    fn resolve_git_config_path(&self, config_path: &Path) -> Option<(PathBuf, String)> {
        let git_root = strip_verbatim_prefix(self.diff_source.git_root()?);
        let resolved_cfg = resolve_path_preserving_leaf(config_path);
        let git_rel = strip_base_prefix(&resolved_cfg, &git_root)?;
        Some((resolved_cfg, git_rel))
    }

    fn read_target_config_cached(
        &self,
        resolved_cfg: &Path,
        git_rel: &str,
    ) -> Result<Option<String>> {
        if let Some(cached) = self.config_target_cache.borrow().get(git_rel) {
            return Ok(cached.clone());
        }
        let (bytes, label) = match self.git_target_tree_rev() {
            Some((git_root, rev)) => {
                let spec = format!("{rev}:{git_rel}");
                let bytes = if git_entry_is_symlink(git_root, rev, git_rel)? {
                    None
                } else {
                    git_show_single_blob(git_root, &spec)?
                };
                (bytes, spec)
            }
            None => (
                read_regular_file_bytes(resolved_cfg)?,
                resolved_cfg.display().to_string(),
            ),
        };
        let text = bytes
            .map(|raw| decode_config_bytes(raw, &label))
            .transpose()?;
        self.config_target_cache
            .borrow_mut()
            .insert(git_rel.to_string(), text.clone());
        Ok(text)
    }

    pub(super) fn read_target_config_text(
        &self,
        config_path: &Path,
    ) -> Result<Option<Option<String>>> {
        let Some((resolved_cfg, git_rel)) = self.resolve_git_config_path(config_path) else {
            return Ok(None);
        };
        Ok(Some(
            self.read_target_config_cached(&resolved_cfg, &git_rel)?,
        ))
    }

    pub(crate) fn read_config_revisions(
        &self,
        config_path: &Path,
    ) -> Result<Option<ConfigRevisions>> {
        let Some((resolved_cfg, git_rel)) = self.resolve_git_config_path(config_path) else {
            return Ok(None);
        };
        let old_text = self
            .read_base_bytes_for_git_rel(&git_rel)?
            .map(|raw| decode_config_bytes(raw, &git_rel))
            .transpose()?;
        let new_text = self.read_target_config_cached(&resolved_cfg, &git_rel)?;
        Ok(Some(ConfigRevisions {
            old_text,
            new_text,
            git_rel,
        }))
    }
}

fn append_workspace_isolation_overrides(
    git_root: &Path,
    scan_root: &Path,
    rev: &str,
    overrides: &mut BTreeMap<PathBuf, Option<Vec<u8>>>,
) -> Result<()> {
    let scan_relative = relative_to_base(scan_root, git_root);
    let mut diff_args = vec![
        "diff",
        "--raw",
        "-z",
        "--no-renames",
        "--ignore-submodules=all",
    ];
    if !rev.is_empty() {
        diff_args.extend(["--end-of-options", rev]);
    }
    let drifted = run_git_scoped(git_root, &diff_args, &scan_relative)?;
    let mut pending = Vec::new();
    let mut queued = BTreeSet::new();
    let mut tokens = drifted.split('\0');
    while let Some(meta) = tokens.next() {
        if meta.is_empty() {
            continue;
        }
        let Some(path) = tokens.next() else {
            break;
        };
        let Some(body) = meta.strip_prefix(':') else {
            continue;
        };
        let mut fields = body.split_whitespace();
        let (src_mode, dst_mode) = (
            fields.next().unwrap_or_default(),
            fields.next().unwrap_or_default(),
        );
        let status = fields.nth(2).unwrap_or_default();
        let target_path = if status.starts_with(['R', 'C']) {
            tokens.next().unwrap_or(path)
        } else {
            path
        };
        if src_mode == "160000" || dst_mode == "160000" {
            continue;
        }
        if let Some(rel) = strip_scan_prefix(target_path, &scan_relative) {
            let abs = scan_root.join(rel);
            if !overrides.contains_key(&abs) && queued.insert(abs.clone()) {
                if matches!(src_mode, "100644" | "100755") {
                    pending.push((abs, format!("{rev}:{target_path}")));
                } else {
                    overrides.insert(abs, None);
                }
            }
        }
    }

    let untracked = run_git_scoped(
        git_root,
        &["ls-files", "-z", "--others", "--exclude-standard"],
        &scan_relative,
    )?;
    for entry in untracked.split('\0').filter(|e| !e.is_empty()) {
        if let Some(rel) = strip_scan_prefix(entry, &scan_relative) {
            let abs = scan_root.join(rel);
            if overrides.contains_key(&abs) || !queued.insert(abs.clone()) {
                continue;
            }
            if rev.is_empty() || git_entry_is_symlink(git_root, rev, entry)? {
                overrides.insert(abs, None);
            } else {
                pending.push((abs, format!("{rev}:{entry}")));
            }
        }
    }

    if !pending.is_empty() {
        let specs: Vec<String> = pending.iter().map(|(_, spec)| spec.clone()).collect();
        for ((abs, _), bytes) in pending
            .into_iter()
            .zip(git_cat_file_batch_blobs(git_root, &specs)?)
        {
            overrides.insert(abs, bytes);
        }
    }
    Ok(())
}

pub(super) fn read_text_file(path: &Path) -> Result<Option<String>> {
    Ok(read_file_bytes(path)?.and_then(|bytes| decode_text_bytes(&bytes)))
}

fn decode_config_bytes(bytes: Vec<u8>, label: &str) -> Result<String> {
    let text = String::from_utf8(bytes)
        .map_err(|err| anyhow::anyhow!("configuration file `{label}` is not valid UTF-8: {err}"))?;
    Ok(text
        .strip_prefix('\u{feff}')
        .map(str::to_owned)
        .unwrap_or(text))
}

struct GitDiffPlan<'a> {
    label: String,
    args: Vec<&'a str>,
    include_untracked: bool,
    include_unborn_unstaged: bool,
}

fn select_git_diff_plan<'a>(
    has_head: bool,
    diff_ref: Option<&'a str>,
    staged: bool,
) -> Result<GitDiffPlan<'a>> {
    let mut args = GIT_DIFF_BASE_ARGS.to_vec();
    if staged {
        args.insert(1, "--cached");
        return Ok(GitDiffPlan {
            label: "staged".into(),
            args,
            include_untracked: false,
            include_unborn_unstaged: false,
        });
    }
    if let Some(reference) = diff_ref {
        let trimmed = reference.trim();
        if trimmed.is_empty() {
            bail!("--diff reference must not be empty");
        }
        if trimmed.starts_with('-') {
            bail!(
                "invalid --diff reference `{reference}`: revision references cannot start with `-`"
            );
        }
        args.extend(["--end-of-options", reference]);
        return Ok(GitDiffPlan {
            label: format!("diff:{reference}"),
            args,
            include_untracked: false,
            include_unborn_unstaged: false,
        });
    }
    if has_head {
        args.extend(["--end-of-options", "HEAD"]);
    } else {
        args.insert(1, "--cached");
    }
    Ok(GitDiffPlan {
        label: "working-tree".into(),
        args,
        include_untracked: true,
        include_unborn_unstaged: !has_head,
    })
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
    let canonical_root = resolve_scan_root(root)
        .with_context(|| format!("failed to resolve target path {}", root.display()))?;
    let scan_base = dir_of_path(&canonical_root).to_path_buf();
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
    let parsed = parse_unified_diff_with_symlinks(&diff_text, &scan_relative);
    let (mut files, mut symlink_paths) = (parsed.files, parsed.symlink_paths);
    if plan.include_unborn_unstaged {
        let unstaged = parse_unified_diff_with_symlinks(
            &run_git_scoped(&git_root, GIT_DIFF_BASE_ARGS, &scan_relative)?,
            &scan_relative,
        );
        symlink_paths.extend(unstaged.symlink_paths);
        for (rel, unstaged_file) in unstaged.files {
            if unstaged_file.is_deleted {
                files.remove(&rel);
            } else {
                let abs = scan_base.join(&rel);
                if is_regular_non_symlink_file(&abs) {
                    files.insert(rel.clone(), new_untracked_changed_file(rel, &abs)?);
                }
            }
        }
    }
    if plan.include_untracked {
        let untracked = run_git_scoped(
            &git_root,
            &["ls-files", "-z", "--others", "--exclude-standard"],
            &scan_relative,
        )?;
        for entry in untracked.split('\0').filter(|e| !e.is_empty()) {
            if let Some(rel) = strip_scan_prefix(entry, &scan_relative)
                && !files.contains_key(&rel)
            {
                let abs = scan_base.join(&rel);
                if is_regular_non_symlink_file(&abs) {
                    files.insert(rel.clone(), new_untracked_changed_file(rel, &abs)?);
                }
            }
        }
    }

    Ok(DiffScope {
        source_label: plan.label,
        diff_source,
        scan_root: Some(scan_base),
        files,
        symlink_paths,
        ..Default::default()
    })
}

pub(in crate::check) fn resolve_path_preserving_leaf(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
            resolve_best_effort(parent).join(name)
        }
        (Some(_), Some(name)) => resolve_best_effort(Path::new(".")).join(name),
        _ => resolve_best_effort(path),
    }
}

fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

fn read_regular_file_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => read_file_bytes(path),
        Ok(_) => Ok(None),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("failed to inspect {}", path.display())),
    }
}

fn new_untracked_changed_file(rel: String, abs_path: &Path) -> Result<ChangedFile> {
    let added_lines: Vec<(usize, String)> = read_text_file(abs_path)?
        .map(|t| {
            t.lines()
                .enumerate()
                .map(|(i, l)| (i + 1, l.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let line_count = added_lines.len() as isize;
    Ok(ChangedFile {
        path: rel,
        renamed_from: None,
        renamed_from_outside_scan: None,
        is_new: true,
        is_deleted: false,
        net_lines: line_count,
        ranges: vec![LineRange {
            start: 1,
            end: line_count.max(1) as usize,
        }],
        added_lines,
        removed_lines: Vec::new(),
        has_hunk_data: true,
    })
}

fn collect_explicit_files(root: &Path, explicit_files: &[PathBuf]) -> Result<DiffScope> {
    let canonical_root = resolve_scan_root(root)
        .with_context(|| format!("failed to resolve target path {}", root.display()))?;
    let scan_base = dir_of_path(&canonical_root).to_path_buf();
    let git_root = try_resolve_git_root(&scan_base)?;
    let has_head = git_root
        .as_deref()
        .map(git_has_head)
        .transpose()?
        .unwrap_or(false);
    let scan_relative = git_root
        .as_deref()
        .map(|gr| relative_to_base(&scan_base, gr))
        .unwrap_or_default();
    let git_context = git_root
        .as_deref()
        .map(|gr| (gr, scan_relative.as_str(), has_head));

    let mut rels = Vec::new();
    for raw in explicit_files {
        let rel = normalize_explicit_path(&scan_base, raw, git_context)?;
        if !rels.contains(&rel) {
            rels.push(rel);
        }
    }

    let (mut diff_files, symlink_paths) = if let Some(gr) = git_root.as_deref().filter(|_| has_head)
    {
        let git_rels: Vec<String> = rels
            .iter()
            .map(|r| join_scan_relative(&scan_relative, r))
            .collect();
        let mut args = GIT_DIFF_BASE_ARGS.to_vec();
        args.extend(["--end-of-options", "HEAD"]);
        let diff_text = if git_rels.iter().any(String::is_empty) {
            run_git_scoped(gr, &args, "")?
        } else {
            let refs: Vec<&str> = git_rels.iter().map(String::as_str).collect();
            run_git_with_paths(gr, &args, &refs)?
        };
        let parsed = parse_unified_diff_with_symlinks(&diff_text, &scan_relative);
        (parsed.files, parsed.symlink_paths)
    } else {
        (BTreeMap::new(), BTreeSet::new())
    };

    let mut files = BTreeMap::new();
    for rel in &rels {
        match git_root.as_deref() {
            None => collect_non_git_explicit_entry(&scan_base, rel, &mut files)?,
            Some(gr) => collect_git_explicit_entry(
                gr,
                &scan_base,
                &scan_relative,
                has_head,
                rel,
                &mut diff_files,
                &mut files,
            )?,
        }
    }

    Ok(DiffScope {
        source_label: "explicit-files".into(),
        diff_source: DiffSource::ExplicitFiles { git_root, has_head },
        scan_root: Some(scan_base),
        files,
        symlink_paths,
        ..Default::default()
    })
}

fn collect_non_git_explicit_entry(
    canonical_root: &Path,
    rel: &str,
    files: &mut BTreeMap<String, ChangedFile>,
) -> Result<()> {
    if rel.is_empty() {
        return walk_explicit_dir_files(canonical_root, canonical_root, files);
    }
    let abs_path = canonical_root.join(rel);
    let meta = match std::fs::symlink_metadata(&abs_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            bail!("explicit --files path `{rel}` does not exist");
        }
        Err(err) => {
            return Err(err).with_context(|| format!("failed to inspect {}", abs_path.display()));
        }
    };
    if meta.file_type().is_dir() {
        walk_explicit_dir_files(canonical_root, &abs_path, files)?;
    } else if meta.file_type().is_file() {
        files.insert(rel.to_string(), ChangedFile::empty(rel.to_string(), false));
    }
    Ok(())
}

fn collect_git_explicit_entry(
    git_root: &Path,
    canonical_root: &Path,
    scan_relative: &str,
    has_head: bool,
    rel: &str,
    diff_files: &mut BTreeMap<String, ChangedFile>,
    files: &mut BTreeMap<String, ChangedFile>,
) -> Result<()> {
    let abs_path = if rel.is_empty() {
        canonical_root.to_path_buf()
    } else {
        canonical_root.join(rel)
    };
    let git_rel = join_scan_relative(scan_relative, rel);
    let is_dir = rel.is_empty()
        || abs_path.is_dir()
        || (has_head
            && !abs_path.exists()
            && git_object_type(git_root, &format!("HEAD:{git_rel}"))?.as_deref() == Some("tree"));
    if is_dir {
        let matching: Vec<String> = diff_files
            .keys()
            .filter(|k| path_is_under_dir(k, rel))
            .cloned()
            .collect();
        for key in matching {
            if let Some(changed) = diff_files.remove(&key) {
                files.insert(key, changed);
            }
        }
        let listings: &[(&[&str], bool)] = if has_head {
            &[
                (&["ls-files", "-z"], false),
                (&["ls-files", "-z", "--others", "--exclude-standard"], true),
            ]
        } else {
            &[(
                &[
                    "ls-files",
                    "-z",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                ],
                true,
            )]
        };
        for &(ls_args, as_untracked) in listings {
            insert_git_listed_files(
                git_root,
                canonical_root,
                scan_relative,
                ls_args,
                &git_rel,
                as_untracked,
                files,
            )?;
        }
        return Ok(());
    }

    if has_head && let Some(changed) = take_diff_entry(diff_files, rel) {
        files.insert(changed.path.clone(), changed);
        return Ok(());
    }
    if abs_path.is_file() {
        let entry = if has_head && git_blob_exists(git_root, &format!("HEAD:{git_rel}"))? {
            ChangedFile::empty(rel.to_string(), false)
        } else {
            new_untracked_changed_file(rel.to_string(), &abs_path)?
        };
        files.insert(rel.to_string(), entry);
        return Ok(());
    }
    if has_head
        && diff_files
            .values()
            .chain(files.values())
            .filter_map(|f| f.renamed_from.as_deref())
            .any(|old| paths_equal_platform(old, rel))
    {
        return Ok(());
    }
    let in_git = (has_head && git_blob_exists(git_root, &format!("HEAD:{git_rel}"))?)
        || git_blob_exists(git_root, &format!(":{git_rel}"))?;
    if in_git {
        let mut entry = ChangedFile::empty(rel.to_string(), false);
        entry.is_deleted = true;
        files.insert(rel.to_string(), entry);
        return Ok(());
    }
    bail!("explicit --files path `{rel}` does not exist on disk or in git HEAD/index")
}

fn walk_explicit_dir_files(
    canonical_root: &Path,
    dir: &Path,
    files: &mut BTreeMap<String, ChangedFile>,
) -> Result<()> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)
        .with_context(|| format!("failed to read directory {}", dir.display()))?
    {
        let entry = entry.with_context(|| format!("failed to read entry in {}", dir.display()))?;
        let file_type = entry
            .file_type()
            .with_context(|| format!("failed to inspect {}", entry.path().display()))?;
        entries.push((entry.path(), file_type));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, file_type) in entries {
        if path.file_name().is_some_and(|n| n == ".git") || file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            walk_explicit_dir_files(canonical_root, &path, files)?;
        } else if file_type.is_file()
            && let Some(rel) = strip_base_prefix(&path, canonical_root).filter(|r| !r.is_empty())
        {
            files
                .entry(rel.clone())
                .or_insert_with(|| ChangedFile::empty(rel, false));
        }
    }
    Ok(())
}

fn insert_git_listed_files(
    git_root: &Path,
    canonical_root: &Path,
    scan_relative: &str,
    ls_args: &[&str],
    git_rel: &str,
    as_untracked: bool,
    files: &mut BTreeMap<String, ChangedFile>,
) -> Result<()> {
    let listed = run_git_scoped(git_root, ls_args, git_rel)?;
    for entry in listed.split('\0').filter(|e| !e.is_empty()) {
        if let Some(child_rel) = strip_scan_prefix(entry, scan_relative)
            && !files.contains_key(&child_rel)
        {
            let child_abs = canonical_root.join(&child_rel);
            if child_abs.is_file() {
                let changed = if as_untracked {
                    new_untracked_changed_file(child_rel.clone(), &child_abs)?
                } else {
                    ChangedFile::empty(child_rel.clone(), false)
                };
                files.insert(child_rel, changed);
            }
        }
    }
    Ok(())
}

fn take_diff_entry(
    diff_files: &mut BTreeMap<String, ChangedFile>,
    rel: &str,
) -> Option<ChangedFile> {
    if let Some(entry) = diff_files.remove(rel) {
        return Some(entry);
    }
    cfg!(windows)
        .then(|| {
            diff_files
                .keys()
                .find(|key| paths_equal_platform(key, rel))
                .cloned()
        })
        .flatten()
        .and_then(|key| diff_files.remove(&key))
}

#[cfg(test)]
pub(crate) struct TestGitRepo {
    pub(crate) dir: PathBuf,
}

#[cfg(test)]
impl TestGitRepo {
    pub(crate) fn new(label: &str) -> Self {
        let dir = Self::temp_dir(label);
        Self::init_at(&dir);
        Self { dir }
    }

    pub(crate) fn temp_dir(label: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "reforge-{label}-{}-{ns}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(crate) fn init_at(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        Self::git_in(dir, &["init", "-q"]);
        Self::git_in(dir, &["config", "user.email", "test@example.com"]);
        Self::git_in(dir, &["config", "user.name", "Test"]);
    }

    pub(crate) fn git_in(cwd: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .env("LC_ALL", "C")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        Self::git_in(&self.dir, args)
    }

    pub(crate) fn write(&self, rel: &str, content: impl AsRef<[u8]>) {
        let path = self.dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    pub(crate) fn commit_all(&self, msg: &str) {
        self.git(&["add", "."]);
        self.git(&["commit", "-q", "-m", msg]);
    }
}

#[cfg(test)]
impl Drop for TestGitRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_diff_ref_spec_and_error_propagation() {
        assert_eq!(
            parse_diff_ref_spec("...feature"),
            DiffRefSpec::TripleDot {
                left: "HEAD",
                right: "feature"
            }
        );
        assert_eq!(
            parse_diff_ref_spec("HEAD~2.."),
            DiffRefSpec::DoubleDot {
                left: "HEAD~2",
                right: "HEAD"
            }
        );
        assert_eq!(parse_diff_ref_spec("HEAD~1"), DiffRefSpec::Single("HEAD~1"));

        let non_git = TestGitRepo::temp_dir("overrides-err");
        let scope = DiffScope {
            source_label: "staged".into(),
            diff_source: DiffSource::Staged {
                git_root: non_git.clone(),
                has_head: true,
            },
            scan_root: Some(non_git.clone()),
            files: BTreeMap::from([("a.rs".into(), ChangedFile::empty("a.rs".into(), false))]),
            ..Default::default()
        };
        assert!(scope.target_source_overrides().is_err());
        let _ = std::fs::remove_dir_all(&non_git);
    }

    #[test]
    fn staged_and_range_overrides_isolate_worktree_binary_and_trees() {
        let repo = TestGitRepo::new("tree-iso");
        repo.write("src/a.rs", "pub fn a() -> i32 { 1 }\n");
        repo.write("src/b.rs", "pub fn b() -> i32 { 1 }\n");
        repo.write("pkg/mod.rs", "pub fn p() {}\n");
        repo.commit_all("A");
        repo.write("src/a.rs", "pub fn a() -> i32 { 2 }\n");
        repo.commit_all("B");

        // Stage binary bytes for src/a.rs, drift src/b.rs unstaged, add untracked src/c.rs & tree-colliding `pkg`.
        repo.write("src/a.rs", [0x00, 0xff, 0xfe]);
        repo.git(&["add", "src/a.rs"]);
        repo.write("src/a.rs", "pub fn unstaged_leak() {}\n");
        repo.write("src/b.rs", "pub fn b() -> i32 { 999 }\n");
        repo.write("src/c.rs", "pub fn c() {}\n");
        std::fs::remove_dir_all(repo.dir.join("pkg")).unwrap();
        repo.write("pkg", "file colliding with tree\n");

        let staged = collect_diff_scope(&repo.dir, None, true, &[]).unwrap();
        let root = staged.scan_root.as_deref().unwrap();
        let s_ov = staged.target_source_overrides().unwrap();
        assert_eq!(
            s_ov.get(&root.join("src/a.rs")),
            Some(&Some(vec![0x00, 0xff, 0xfe]))
        );
        assert_eq!(
            s_ov.get(&root.join("src/b.rs")),
            Some(&Some(b"pub fn b() -> i32 { 1 }\n".to_vec()))
        );
        assert_eq!(s_ov.get(&root.join("src/c.rs")), Some(&None));
        assert_eq!(s_ov.get(&root.join("pkg")), Some(&None));
        assert_eq!(
            s_ov.get(&root.join("pkg/mod.rs")),
            Some(&Some(b"pub fn p() {}\n".to_vec()))
        );

        let range = collect_diff_scope(&repo.dir, Some("HEAD~1..HEAD"), false, &[]).unwrap();
        let r_ov = range.target_source_overrides().unwrap();
        assert_eq!(
            r_ov.get(&root.join("src/a.rs")),
            Some(&Some(b"pub fn a() -> i32 { 2 }\n".to_vec()))
        );
        assert_eq!(r_ov.get(&root.join("src/c.rs")), Some(&None));
        assert_eq!(r_ov.get(&root.join("pkg")), Some(&None));
    }

    #[test]
    fn explicit_files_expands_dirs_renames_deleted_blobs_and_rejects_typos() {
        let repo = TestGitRepo::new("explicit-all");
        repo.write("src/mod.rs", "pub fn a() -> i32 { 1 }\n");
        repo.write("src/clean.rs", "pub fn c() {}\n");
        repo.write("src/deleted.rs", "pub fn gone() {}\n");
        repo.write("removed_dir/old.rs", "pub fn old() {}\n");
        repo.write("src/old_name.rs", "pub fn stable() {}\n");
        repo.commit_all("init");

        repo.write("src/mod.rs", "pub fn a() -> i32 { 2 }\n");
        repo.write("src/new.rs", "pub fn added() {}\n");
        std::fs::remove_file(repo.dir.join("src/deleted.rs")).unwrap();
        std::fs::remove_dir_all(repo.dir.join("removed_dir")).unwrap();
        repo.git(&["mv", "src/old_name.rs", "src/new_name.rs"]);

        let dir_scope =
            collect_diff_scope(&repo.dir, None, false, &[PathBuf::from("src")]).unwrap();
        assert!(!dir_scope.contains_path("src"));
        assert!(
            dir_scope
                .get("src/clean.rs")
                .is_some_and(|f| !f.has_hunk_data && !f.is_new)
        );
        assert!(dir_scope.contains_path("src/new.rs"));
        assert!(
            dir_scope
                .get("src/deleted.rs")
                .is_some_and(|f| f.is_deleted)
        );

        let tree_scope =
            collect_diff_scope(&repo.dir, None, false, &[PathBuf::from("removed_dir")]).unwrap();
        assert!(
            tree_scope
                .get("removed_dir/old.rs")
                .is_some_and(|f| f.is_deleted)
        );
        assert!(
            collect_diff_scope(&repo.dir, None, false, &[PathBuf::from("src/typo.rs")]).is_err()
        );

        for pair in [
            vec![
                PathBuf::from("src/old_name.rs"),
                PathBuf::from("src/new_name.rs"),
            ],
            vec![
                PathBuf::from("src/new_name.rs"),
                PathBuf::from("src/old_name.rs"),
            ],
        ] {
            let scope = collect_diff_scope(&repo.dir, None, false, &pair).unwrap();
            assert_eq!(scope.changed_paths(), vec!["src/new_name.rs".to_string()]);
            assert_eq!(
                scope
                    .get("src/new_name.rs")
                    .unwrap()
                    .renamed_from
                    .as_deref(),
                Some("src/old_name.rs")
            );
        }
    }

    #[test]
    fn config_reads_enforce_utf8_strip_bom_skip_corrupt_base_and_ignore_symlinks() {
        let repo = TestGitRepo::new("cfg-sym");
        repo.write("reforge.toml", [0xff, 0xfe, 0x80]);
        repo.write("src/app.rs", "pub fn ok() {}\n");
        repo.write("pkg/mod.rs", "pub fn p() {}\n");
        repo.commit_all("corrupt head");

        repo.write("reforge.toml", "\u{feff}version = 2\n");
        repo.git(&["add", "reforge.toml"]);
        let staged = collect_diff_scope(&repo.dir, None, true, &[]).unwrap();
        assert_eq!(
            staged
                .read_target_config_text(&repo.dir.join("reforge.toml"))
                .unwrap(),
            Some(Some("version = 2\n".into()))
        );
        assert!(
            staged
                .read_config_revisions(&repo.dir.join("reforge.toml"))
                .is_err()
        );
        assert_eq!(staged.read_base_file("pkg").unwrap(), None);

        // Invalid UTF-8 staged config fails closed; symlink 120000 returns None.
        repo.write("reforge.toml", [0xff, 0xfe]);
        repo.git(&["add", "reforge.toml"]);
        assert!(
            collect_diff_scope(&repo.dir, None, true, &[])
                .unwrap()
                .read_target_config_text(&repo.dir.join("reforge.toml"))
                .is_err()
        );

        repo.write("reforge.toml", "version = 2\n");
        repo.commit_all("valid");
        repo.write("link_target.txt", "target");
        let sha = repo.git(&["hash-object", "-w", "link_target.txt"]);
        std::fs::remove_file(repo.dir.join("link_target.txt")).unwrap();
        for p in ["reforge.toml", "src/app.rs"] {
            repo.git(&[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("120000,{sha},{p}"),
            ]);
        }
        let sym_staged = collect_diff_scope(&repo.dir, None, true, &[]).unwrap();
        assert_eq!(
            sym_staged
                .read_target_config_text(&repo.dir.join("reforge.toml"))
                .unwrap(),
            Some(None)
        );
        assert_eq!(sym_staged.read_target_file("src/app.rs").unwrap(), None);
        repo.git(&["commit", "-q", "-m", "symlinks"]);
        let sym_range = collect_diff_scope(&repo.dir, Some("HEAD~1..HEAD"), false, &[]).unwrap();
        assert_eq!(
            sym_range
                .read_target_config_text(&repo.dir.join("reforge.toml"))
                .unwrap(),
            Some(None)
        );
        assert_eq!(sym_range.read_target_file("src/app.rs").unwrap(), None);
    }
}
