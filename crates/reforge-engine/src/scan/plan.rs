use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use ignore::{DirEntry, WalkBuilder};

use crate::execution::EffectiveConfig;
use crate::index::{is_test_dir_path, is_test_path};
use crate::model::{SourceFailure, SourceFailureReason};
use crate::pathing::{
    dir_of_path, display_path, normalize_lookup_path, relative_or_original, relative_path,
    strip_root_prefix,
};

use super::file_analysis::is_supported_source;
use super::ignore_policy::OverrideIgnoreCache;
use super::{
    IgnorePaths, SourceOverrides, WorkspacePlan, has_excluded_relative_segment, ignore_policy,
    is_excluded_path_segment, override_lookup_key,
};

pub(super) fn collect_source_scan_plan(
    root: &Path,
    args: &EffectiveConfig,
    source_overrides: &SourceOverrides,
) -> Result<WorkspacePlan> {
    let policy = ignore_policy::IgnorePolicy::for_root(root, !args.filters.no_gitignore)?;
    let ignores = IgnorePaths::new(&args.filters.ignore_paths)?;
    let ignore_root = dir_of_path(root);
    let collector = PlanCollector {
        root,
        ignore_root,
        args,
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

struct PlanCollector<'a> {
    root: &'a Path,
    ignore_root: &'a Path,
    args: &'a EffectiveConfig,
    ignores: IgnorePaths,
    policy: ignore_policy::IgnorePolicy,
    source_overrides: &'a SourceOverrides,
}

impl PlanCollector<'_> {
    fn collect_single_file(self) -> WorkspacePlan {
        let mut plan = WorkspacePlan::default();
        let deleted = matches!(self.source_overrides.get(self.root), Some(None));
        if !deleted
            && is_supported_source(self.root)
            && !is_excluded_test_path(self.root, self.ignore_root, false, self.args)
            && !self.ignores.matches(self.root, self.ignore_root)
        {
            plan.source_files.push(self.root.to_path_buf());
        }
        plan.ignore_policy_digest = self.policy.digest(self.root);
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

        let (root_f, args_f, ignores_f) = (
            self.root.to_path_buf(),
            self.args.clone(),
            self.ignores.clone(),
        );
        let walker = builder
            .filter_entry(move |e| should_visit_entry(e, &root_f, &args_f, &ignores_f))
            .build();

        let mut seen = BTreeSet::new();
        for entry in walker {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    let mut paths = Vec::new();
                    collect_ignore_error_paths(&error, &mut paths);
                    if paths.is_empty() {
                        return Err(error.into());
                    }
                    for path in paths {
                        plan.source_failures.push(SourceFailure {
                            path: relative_path(self.root, &display_path(path)),
                            reason: SourceFailureReason::IoError,
                        });
                    }
                    continue;
                }
            };
            let Some(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                plan.directories_scanned += 1;
                self.policy.observe_directory(
                    entry.path(),
                    !self.args.filters.no_gitignore,
                    false,
                )?;
            } else if ft.is_file() && is_supported_source(entry.path()) {
                let path = entry.path().to_path_buf();
                if matches!(self.source_overrides.get(&path), Some(None)) {
                    continue;
                }
                seen.insert(override_lookup_key(&normalize_lookup_path(&path)));
                count_source_file_parent(&path, &mut plan.directory_source_files);
                plan.source_files.push(path);
            }
        }

        self.merge_added_overrides(&mut plan, &mut seen);
        plan.ignore_policy_digest = self.policy.digest(self.root);
        Ok(plan)
    }

    fn merge_added_overrides(&self, plan: &mut WorkspacePlan, seen: &mut BTreeSet<String>) {
        if self.source_overrides.is_empty() {
            return;
        }
        let norm_root = normalize_lookup_path(self.root);
        let mut ignore_cache = self
            .policy
            .override_ignore_cache(self.args.filters.no_gitignore);
        for (key, override_path, content) in self.source_overrides.iter() {
            if content.is_none() || seen.contains(key) {
                continue;
            }
            let Some(rel) = strip_root_prefix(override_path, &norm_root) else {
                continue;
            };
            if !is_supported_source(override_path)
                || !should_include_override_path(
                    override_path,
                    &rel,
                    &norm_root,
                    self.args,
                    &self.ignores,
                    &mut ignore_cache,
                )
            {
                continue;
            }
            seen.insert(key.to_owned());
            count_source_file_parent(override_path, &mut plan.directory_source_files);
            plan.source_files.push(override_path.clone());
        }
    }
}

fn should_include_override_path(
    path: &Path,
    rel: &Path,
    root: &Path,
    args: &EffectiveConfig,
    ignores: &IgnorePaths,
    ignore_cache: &mut OverrideIgnoreCache,
) -> bool {
    if ignores.matches(path, root) || is_excluded_test_path(path, root, false, args) {
        return false;
    }
    if has_excluded_relative_segment(&rel.to_string_lossy(), &args.filters) {
        return false;
    }
    !ignore_cache.is_ignored(path, rel, root)
}

fn count_source_file_parent(path: &Path, counts: &mut BTreeMap<PathBuf, usize>) {
    if let Some(parent) = path.parent() {
        *counts.entry(parent.to_path_buf()).or_insert(0) += 1;
    }
}

fn should_visit_entry(
    entry: &DirEntry,
    root: &Path,
    args: &EffectiveConfig,
    ignores: &IgnorePaths,
) -> bool {
    if entry.path() == root {
        return true;
    }
    let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
    let excluded_segment = entry
        .file_name()
        .to_str()
        .is_some_and(|name| is_excluded_path_segment(name, is_dir, &args.filters));
    !excluded_segment
        && !ignores.matches(entry.path(), root)
        && !is_excluded_test_path(entry.path(), root, is_dir, args)
}

fn is_excluded_test_path(path: &Path, root: &Path, is_dir: bool, args: &EffectiveConfig) -> bool {
    if !args.filters.exclude_tests {
        return false;
    }
    let rel = relative_or_original(path, root);
    if is_dir {
        is_test_dir_path(&rel)
    } else {
        is_test_path(&rel)
    }
}

fn collect_ignore_error_paths<'a>(err: &'a ignore::Error, out: &mut Vec<&'a Path>) {
    match err {
        ignore::Error::WithPath { path, .. } => out.push(path.as_path()),
        ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => {
            collect_ignore_error_paths(err, out);
        }
        ignore::Error::Loop { child, .. } => out.push(child.as_path()),
        ignore::Error::Partial(errors) => {
            errors
                .iter()
                .for_each(|e| collect_ignore_error_paths(e, out));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_deduplicate_case_and_relative_variants_and_respect_ignore_files() {
        let root = std::env::temp_dir().join(format!("reforge-plan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("fixtures")).unwrap();
        std::fs::write(root.join(".ignore"), "fixtures/\n").unwrap();
        std::fs::write(root.join(".gitignore"), "fixtures/\n").unwrap();
        std::fs::write(root.join("fixtures/.gitignore"), "!resurrected.rs\n").unwrap();
        let canonical = crate::pathing::resolve_scan_root(&root).unwrap();

        let variant = if cfg!(windows) {
            PathBuf::from(canonical.to_string_lossy().to_ascii_uppercase()).join("src/added.rs")
        } else {
            canonical.join("src/../src/added.rs")
        };
        let raw = BTreeMap::from([
            (variant, Some(b"pub fn added() {}\n".to_vec())),
            (
                canonical.join("src/sub/../added.rs"),
                Some(b"pub fn added() {}\n".to_vec()),
            ),
            (
                canonical.join("fixtures/resurrected.rs"),
                Some(b"pub fn r() {}\n".to_vec()),
            ),
        ]);
        let overrides = SourceOverrides::new(&raw, &canonical, None);
        let args = EffectiveConfig::default();
        let plan = collect_source_scan_plan(&canonical, &args, &overrides).unwrap();
        assert_eq!(plan.source_files, vec![canonical.join("src/added.rs")]);

        let raw_root = PathBuf::from(if cfg!(windows) {
            r"C:\link\repo"
        } else {
            "/var/repo"
        });
        let reanchored = SourceOverrides::new(
            &BTreeMap::from([(raw_root.join("src/a.rs"), Some(b"pub fn a() {}\n".to_vec()))]),
            &canonical,
            Some(&raw_root),
        );
        assert!(reanchored.get(&canonical.join("src/a.rs")).is_some());
        let _ = std::fs::remove_dir_all(&root);
    }
}
