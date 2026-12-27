use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use ignore::{DirEntry, WalkBuilder};

use crate::execution::EffectiveConfig;
use crate::index::is_test_path;

use super::{DEFAULT_EXCLUDED_DIRS, IgnorePaths, WorkspacePlan, ignore_policy};

pub(super) fn collect_source_scan_plan(
    root: &Path,
    args: &EffectiveConfig,
) -> Result<WorkspacePlan> {
    collect_source_scan_plan_with(root, args, is_supported_source, true)
}

pub(super) fn collect_source_scan_plan_with(
    root: &Path,
    args: &EffectiveConfig,
    accepts: impl Fn(&Path) -> bool,
    compute_policy: bool,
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
}

impl<F: Fn(&Path) -> bool> PlanCollector<'_, F> {
    fn collect_single_file(self) -> WorkspacePlan {
        let mut plan = WorkspacePlan::default();
        if (self.accepts)(self.root)
            && should_scan_source_file_in_root(self.root, self.args)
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
        let ignores = self.ignores;
        let walker = builder
            .filter_entry(move |entry| {
                should_visit_entry(entry, &root_for_filter, &args_for_filter, &ignores)
            })
            .build();

        for entry in walker {
            let entry = entry?;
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
                && !is_excluded_test_path(entry.path(), self.args)
            {
                let path = entry.path().to_path_buf();
                count_source_file_parent(&path, &mut plan.directory_source_files);
                plan.source_files.push(path);
            }
        }

        if let Some(policy) = &self.policy {
            plan.ignore_policy_digest = policy.digest(self.root);
        }
        Ok(plan)
    }
}

fn count_source_file_parent(path: &Path, directory_source_files: &mut BTreeMap<PathBuf, usize>) {
    if let Some(parent) = path.parent() {
        *directory_source_files
            .entry(parent.to_path_buf())
            .or_insert(0) += 1;
    }
}

pub(super) fn is_supported_source(path: &Path) -> bool {
    crate::lang::language_name_for_path(path).is_some()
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
    is_root
        || ((args.filters.include_hidden || !is_hidden(entry))
            && (args.filters.include_generated || !is_default_excluded_dir(entry)))
            && !ignores.matches(entry.path(), root)
            && !is_excluded_test_path(entry.path(), args)
}

fn is_excluded_test_path(path: &Path, args: &EffectiveConfig) -> bool {
    args.filters.exclude_tests && is_test_path(path)
}

pub(super) fn should_scan_source_file_in_root(path: &Path, args: &EffectiveConfig) -> bool {
    !is_excluded_test_path(path, args)
}
