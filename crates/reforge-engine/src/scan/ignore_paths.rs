use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use globset::GlobSet;

use crate::execution::ScopeConfig;

use super::DEFAULT_EXCLUDED_DIRS;

pub(crate) fn is_excluded_path_segment(name: &str, is_dir: bool, filters: &ScopeConfig) -> bool {
    (!filters.include_hidden && name.starts_with('.') && name != "." && name != "..")
        || (!filters.include_generated && is_dir && DEFAULT_EXCLUDED_DIRS.contains(&name))
}

pub(crate) fn has_excluded_relative_segment(rel: &str, filters: &ScopeConfig) -> bool {
    if filters.include_hidden && filters.include_generated {
        return false;
    }
    let normalized = reforge_schema::normalize_slashes(rel);
    let mut segments = normalized
        .split('/')
        .filter(|seg| !seg.is_empty())
        .peekable();
    while let Some(seg) = segments.next() {
        let is_dir_segment = segments.peek().is_some();
        if is_excluded_path_segment(seg, is_dir_segment, filters) {
            return true;
        }
    }
    false
}

pub(crate) fn ignored_relative_paths(
    patterns: &[String],
    paths: &[String],
) -> Result<BTreeSet<String>> {
    if patterns.is_empty() {
        return Ok(BTreeSet::new());
    }
    let ignores = IgnorePaths::new(patterns)?;
    let root = Path::new("");
    Ok(paths
        .iter()
        .filter(|path| {
            let normalized = crate::pathing::normalize_control_path(path);
            ignores.matches(Path::new(&normalized), root)
        })
        .cloned()
        .collect())
}

/// Compiled once per traversal and cheaply cloneable via `Arc`.
/// Matching a directory prunes its entire subtree.
#[derive(Clone)]
pub(crate) struct IgnorePaths(Arc<GlobSet>);

impl IgnorePaths {
    pub(crate) fn new(patterns: &[String]) -> Result<Self> {
        Ok(Self(Arc::new(crate::pathing::compile_ignore_glob_set(
            patterns,
        )?)))
    }

    pub(crate) fn matches(&self, path: &Path, root: &Path) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let relative = crate::pathing::relative_or_original(path, root);
        // Checking ancestors preserves literal directory-prefix exclusions and
        // makes direct file scans obey the same semantics as directory traversal.
        relative
            .ancestors()
            .filter(|p| !p.as_os_str().is_empty())
            .any(|p| self.0.is_match(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_root_relative_globs_and_literal_subtrees() {
        let ignores = IgnorePaths::new(&[
            "vendor/".into(),
            "**/generated/**".into(),
            "*.min.js".into(),
            "src/test_?.[jt]s".into(),
            "{cases,audits}/**".into(),
            "windows\\cache".into(),
            "./local".into(),
            "././vendor\\out/".into(),
        ])
        .unwrap();
        let root = Path::new("/repo");
        for path in [
            "vendor",
            "vendor/a/b.py",
            "src/generated/a.rs",
            "generated/a.rs",
            "app.min.js",
            "src/test_a.ts",
            "cases/a.py",
            "audits/a.py",
            "windows/cache/a.py",
            "local/a.py",
            "vendor/out/a.rs",
        ] {
            assert!(ignores.matches(&root.join(path), root), "{path}");
        }
        for path in [
            "vendorized/a.py",
            "src/vendor/a.py",
            "src/app.min.js",
            "src/test_ab.ts",
            "src/main.rs",
        ] {
            assert!(!ignores.matches(&root.join(path), root), "{path}");
        }
    }

    #[test]
    fn rejects_invalid_patterns_even_without_files() {
        assert!(
            IgnorePaths::new(&["[invalid".into()])
                .err()
                .unwrap()
                .to_string()
                .contains("scope.ignore-paths[0]")
        );
        assert!(
            !IgnorePaths::new(&["".into(), "/".into()])
                .unwrap()
                .matches(Path::new("/repo/main.rs"), Path::new("/repo"))
        );
    }

    #[test]
    fn prunes_excluded_directories_before_reading_sources() {
        let root =
            std::env::temp_dir().join(format!("reforge-glob-pruning-{}", std::process::id()));
        std::fs::create_dir_all(root.join("cases/deep")).unwrap();
        std::fs::write(root.join("cases/deep/broken.py"), [0xff]).unwrap();
        std::fs::write(root.join("main.py"), "pass\n").unwrap();
        let mut args = crate::execution::EffectiveConfig::default();
        args.filters.ignore_paths = vec!["cases/**".into()];
        let empty_overrides = super::super::SourceOverrides::default();
        let plan = super::super::collect_source_scan_plan(&root, &args, &empty_overrides).unwrap();
        assert_eq!(plan.source_files, vec![root.join("main.py")]);
        assert_eq!(plan.directories_scanned, 1);
        args.filters.ignore_paths = vec!["*.py".into()];
        assert!(
            super::super::collect_source_scan_plan(&root.join("main.py"), &args, &empty_overrides)
                .unwrap()
                .source_files
                .is_empty()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn matches_windows_case_variant_and_verbatim_paths_under_root() {
        let ignores = IgnorePaths::new(&["vendor/**".into()]).unwrap();
        assert!(ignores.matches(
            Path::new(r"\\?\C:\Repo\vendor\dep.rs"),
            Path::new(r"c:\repo")
        ));
        assert!(ignores.matches(Path::new(r"C:\REPO\vendor\dep.rs"), Path::new(r"c:\repo")));
        assert!(!ignores.matches(Path::new(r"C:\REPO\src\main.rs"), Path::new(r"c:\repo")));
    }
}
