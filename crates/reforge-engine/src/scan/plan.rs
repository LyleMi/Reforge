use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use ignore::{DirEntry, WalkBuilder};

use crate::execution::EffectiveConfig;
use crate::index::{is_test_dir_path, is_test_path};
use crate::model::{SourceFailure, SourceFailureReason};
use crate::pathing::{display_path, normalize_lookup_path, relative_path};

use super::file_analysis::is_supported_source;
use super::{DEFAULT_EXCLUDED_DIRS, IgnorePaths, WorkspacePlan, ignore_policy};

pub(super) fn collect_source_scan_plan(
    root: &Path,
    args: &EffectiveConfig,
    source_overrides: &BTreeMap<PathBuf, Option<String>>,
) -> Result<WorkspacePlan> {
    collect_source_scan_plan_with(root, args, is_supported_source, true, source_overrides)
}

pub(super) fn collect_source_scan_plan_with(
    root: &Path,
    args: &EffectiveConfig,
    accepts: impl Fn(&Path) -> bool,
    compute_policy: bool,
    source_overrides: &BTreeMap<PathBuf, Option<String>>,
) -> Result<WorkspacePlan> {
    let policy = compute_policy
        .then(|| ignore_policy::IgnorePolicy::for_root(root, !args.filters.no_gitignore))
        .transpose()?;
    let ignores = IgnorePaths::new(&args.filters.ignore_paths)?;
    let ignore_root = if root.is_file() {
        root.parent().unwrap_or(root)
    } else {
        root
    };
    let collector = PlanCollector {
        root,
        ignore_root,
        args,
        accepts,
        ignores,
        policy,
        source_overrides,
    };
    if root.is_file() {
        Ok(collector.collect_single_file())
    } else {
        collector.collect_directory()
    }
}

struct PlanCollector<'a, F> {
    root: &'a Path,
    ignore_root: &'a Path,
    args: &'a EffectiveConfig,
    accepts: F,
    ignores: IgnorePaths,
    policy: Option<ignore_policy::IgnorePolicy>,
    source_overrides: &'a BTreeMap<PathBuf, Option<String>>,
}

impl<F: Fn(&Path) -> bool> PlanCollector<'_, F> {
    fn collect_single_file(self) -> WorkspacePlan {
        let mut plan = WorkspacePlan::default();
        let norm_root = normalize_lookup_path(self.root);
        let deleted_in_override = matches!(self.source_overrides.get(&norm_root), Some(None));
        if !deleted_in_override
            && (self.accepts)(self.root)
            && should_scan_source_file_in_root(self.root, self.ignore_root, self.args)
            && !self.ignores.matches(self.root, self.ignore_root)
        {
            plan.source_files.push(self.root.to_path_buf());
        }
        if let Some(policy) = &self.policy {
            plan.ignore_policy_digest = policy.digest(self.root);
        }
        plan
    }

    fn collect_directory(mut self) -> Result<WorkspacePlan> {
        let mut plan = WorkspacePlan::default();
        let mut builder = WalkBuilder::new(self.root);
        builder
            .hidden(!self.args.filters.include_hidden)
            .git_ignore(!self.args.filters.no_gitignore)
            .git_global(!self.args.filters.no_gitignore)
            .git_exclude(!self.args.filters.no_gitignore)
            .require_git(false);

        let root_for_filter = self.root.to_path_buf();
        let args_for_filter = self.args.clone();
        let ignores_for_filter = IgnorePaths::new(&self.args.filters.ignore_paths)?;
        let walker = builder
            .filter_entry(move |entry| {
                should_visit_entry(
                    entry,
                    &root_for_filter,
                    &args_for_filter,
                    &ignores_for_filter,
                )
            })
            .build();

        let mut seen_paths = BTreeSet::new();
        for entry in walker {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    if let Some(path) = extract_ignore_error_path(&error) {
                        plan.source_failures.push(SourceFailure {
                            path: relative_path(self.root, &display_path(path)),
                            reason: SourceFailureReason::IoError,
                        });
                        continue;
                    }
                    return Err(error.into());
                }
            };
            let Some(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                plan.directories_scanned += 1;
                if let Some(policy) = &mut self.policy {
                    policy.observe_directory(entry.path(), !self.args.filters.no_gitignore)?;
                }
            } else if file_type.is_file()
                && (self.accepts)(entry.path())
                && !is_excluded_test_path(entry.path(), self.root, false, self.args)
            {
                let path = entry.path().to_path_buf();
                let norm = normalize_lookup_path(&path);
                if matches!(self.source_overrides.get(&norm), Some(None)) {
                    continue;
                }
                seen_paths.insert(norm);
                count_source_file_parent(&path, &mut plan.directory_source_files);
                plan.source_files.push(path);
            }
        }

        for (override_path, content) in self.source_overrides {
            if content.is_none() || seen_paths.contains(override_path) {
                continue;
            }
            if !override_path.starts_with(self.root)
                || !(self.accepts)(override_path)
                || !should_include_override_path(
                    override_path,
                    self.root,
                    self.args,
                    &self.ignores,
                )
            {
                continue;
            }
            count_source_file_parent(override_path, &mut plan.directory_source_files);
            plan.source_files.push(override_path.clone());
        }

        if let Some(policy) = &self.policy {
            plan.ignore_policy_digest = policy.digest(self.root);
        }
        Ok(plan)
    }
}

fn should_include_override_path(
    path: &Path,
    root: &Path,
    args: &EffectiveConfig,
    ignores: &IgnorePaths,
) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    if ignores.matches(path, root) || is_excluded_test_path(path, root, false, args) {
        return false;
    }
    let mut components = rel.components().peekable();
    while let Some(component) = components.next() {
        let is_dir_segment = components.peek().is_some();
        let Some(name) = component.as_os_str().to_str() else {
            continue;
        };
        if !args.filters.include_hidden && name.starts_with('.') {
            return false;
        }
        if !args.filters.include_generated
            && is_dir_segment
            && DEFAULT_EXCLUDED_DIRS.contains(&name)
        {
            return false;
        }
    }
    true
}

fn count_source_file_parent(path: &Path, directory_source_files: &mut BTreeMap<PathBuf, usize>) {
    if let Some(parent) = path.parent() {
        *directory_source_files
            .entry(parent.to_path_buf())
            .or_insert(0) += 1;
    }
}

fn is_hidden(entry: &DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .is_some_and(|name| name.starts_with('.'))
}

fn is_default_excluded_dir(entry: &DirEntry) -> bool {
    entry
        .file_type()
        .is_some_and(|file_type| file_type.is_dir())
        && entry
            .file_name()
            .to_str()
            .is_some_and(|name| DEFAULT_EXCLUDED_DIRS.contains(&name))
}

fn should_visit_entry(
    entry: &DirEntry,
    root: &Path,
    args: &EffectiveConfig,
    ignores: &IgnorePaths,
) -> bool {
    let is_root = entry.path() == root;
    let is_dir = entry
        .file_type()
        .is_some_and(|file_type| file_type.is_dir());
    is_root
        || ((args.filters.include_hidden || !is_hidden(entry))
            && (args.filters.include_generated || !is_default_excluded_dir(entry)))
            && !ignores.matches(entry.path(), root)
            && !is_excluded_test_path(entry.path(), root, is_dir, args)
}

fn is_excluded_test_path(path: &Path, root: &Path, is_dir: bool, args: &EffectiveConfig) -> bool {
    if !args.filters.exclude_tests {
        return false;
    }
    let rel = path.strip_prefix(root).unwrap_or(path);
    if is_dir {
        is_test_dir_path(rel)
    } else {
        is_test_path(rel)
    }
}

pub(super) fn should_scan_source_file_in_root(
    path: &Path,
    root: &Path,
    args: &EffectiveConfig,
) -> bool {
    !is_excluded_test_path(path, root, false, args)
}

fn extract_ignore_error_path(err: &ignore::Error) -> Option<&Path> {
    match err {
        ignore::Error::WithPath { path, .. } => Some(path.as_path()),
        ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => {
            extract_ignore_error_path(err)
        }
        ignore::Error::Loop { child, .. } => Some(child.as_path()),
        ignore::Error::Partial(errors) => errors.iter().find_map(extract_ignore_error_path),
        _ => None,
    }
}
