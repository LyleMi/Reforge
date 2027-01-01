use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};

mod git;
mod rust_modules;

#[cfg(test)]
pub(crate) use git::canonicalize_remote_url;
pub(crate) use git::{git_path, git_revision, workspace_identity};
pub(crate) use rust_modules::{
    RustScopeTarget, is_rust_crate_root_file, resolve_rust_restricted_scope,
    rust_ancestor_scope_target, rust_crate_root, rust_crate_source_root, rust_module_directory,
    rust_module_subtree_prefix, rust_subtree_contains_file,
};

pub(crate) fn normalize_glob_pattern(pattern: &str) -> String {
    let normalized = reforge_schema::normalize_slashes(pattern);
    let mut trimmed = normalized.as_ref();
    while let Some(rest) = trimmed
        .strip_prefix('/')
        .or_else(|| trimmed.strip_prefix("./"))
    {
        trimmed = rest;
    }
    trimmed.trim_end_matches('/').to_string()
}

pub(crate) fn compile_architecture_glob(pattern: &str) -> Result<Glob> {
    let normalized = normalize_glob_pattern(pattern);
    if normalized.is_empty() {
        bail!("invalid empty glob `{pattern}`");
    }
    GlobBuilder::new(&normalized)
        .backslash_escape(false)
        .build()
        .map_err(|error| anyhow::anyhow!("invalid glob `{pattern}`: {error}"))
}

pub(crate) fn compile_ignore_glob_set(patterns: &[String]) -> Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for (index, original) in patterns.iter().enumerate() {
        let normalized = normalize_glob_pattern(original);
        let pattern = normalized.as_str();
        // Preserve empty-exclusion semantics.
        if pattern.is_empty() {
            continue;
        }
        // `cases/**` also matches `cases` so directory traversal can prune the entire subtree.
        for candidate in std::iter::once(pattern).chain(pattern.strip_suffix("/**")) {
            let glob = GlobBuilder::new(candidate)
                .literal_separator(true)
                .backslash_escape(false)
                .build()
                .with_context(|| {
                    format!("scope.ignore-paths[{index}] contains invalid glob {original:?}")
                })?;
            builder.add(glob);
        }
    }
    builder.build().context("failed to compile ignore paths")
}

pub(crate) fn normalize_path_text(path: &str) -> Cow<'_, str> {
    match reforge_schema::normalize_slashes(path) {
        Cow::Borrowed(s) => reforge_schema::strip_windows_verbatim_prefix(s),
        Cow::Owned(owned) => match reforge_schema::strip_windows_verbatim_prefix(&owned) {
            Cow::Borrowed(s) if s.len() == owned.len() => Cow::Owned(owned),
            other => Cow::Owned(other.into_owned()),
        },
    }
}

pub fn dir_of_path(path: &Path) -> &Path {
    if path.is_file() {
        match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            Some(_) => Path::new("."),
            None => path,
        }
    } else if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    }
}

pub(crate) fn relative_or_original<'a>(path: &'a Path, root: &Path) -> Cow<'a, Path> {
    match strip_root_prefix(path, root) {
        Some(rel) => Cow::Owned(rel),
        None => Cow::Borrowed(path),
    }
}

pub(crate) fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or(".", |(parent, _)| parent)
}

pub(crate) fn is_dir_or_ancestor(ancestor: &str, dir: &str) -> bool {
    ancestor == "."
        || dir == ancestor
        || dir
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub fn normalize_control_path(path: &str) -> String {
    let normalized = normalize_path_text(path);
    normalized
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_string()
}

/// Strip Windows `\\?\` / `\\?\UNC\` verbatim path prefixes while preserving normal paths.
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let stripped = if text
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"\\?\unc\"))
    {
        Some(format!(r"\\{}", &text[8..]))
    } else {
        text.strip_prefix(r"\\?\").map(str::to_owned)
    };
    stripped.map_or_else(|| path.to_path_buf(), PathBuf::from)
}

/// Canonicalize a scan root path and strip any Windows verbatim prefix.
pub fn resolve_scan_root(path: &Path) -> Result<PathBuf> {
    let canonical = path
        .canonicalize()
        .with_context(|| format!("failed to resolve path {}", path.display()))?;
    Ok(strip_verbatim_prefix(&canonical))
}

pub(crate) fn display_path(path: &Path) -> String {
    normalize_path_text(&path.to_string_lossy()).into_owned()
}

/// Lexically normalize `.` and `..` path components for deterministic lookup keys
/// without touching the filesystem.
pub fn normalize_lookup_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut has_root = false;
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                has_root = true;
                out.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !has_root {
                    out.push(component.as_os_str());
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

pub(crate) fn is_windows_absolute(path: &str) -> bool {
    reforge_schema::is_windows_drive_absolute(path) || reforge_schema::is_unc_path(path)
}

pub(crate) fn is_normalized_absolute(path: &str) -> bool {
    path.starts_with('/') || is_windows_absolute(path)
}

pub(crate) fn paths_equal_normalized(left: &str, right: &str) -> bool {
    left == right
        || (is_windows_absolute(left)
            && is_windows_absolute(right)
            && left.eq_ignore_ascii_case(right))
}

fn lexical_path_text(path: &Path) -> String {
    let canonical = reforge_schema::canonical_path(&path.to_string_lossy());
    if canonical == "." {
        String::new()
    } else {
        canonical
    }
}

/// Strip `root` from `path` lexically while enforcing path boundaries, Windows
/// case-insensitivity, verbatim-prefix normalization, and rejecting `..` escapes.
pub fn strip_root_prefix(path: &Path, root: &Path) -> Option<PathBuf> {
    let path_str = lexical_path_text(path);
    let root_str = lexical_path_text(root);
    let win_abs = is_windows_absolute(&path_str);
    if win_abs != is_windows_absolute(&root_str) {
        return None;
    }

    let relative = if root_str.is_empty() {
        (!path_str.starts_with('/')).then_some(path_str.as_str())
    } else if root_str == "/" {
        path_str.strip_prefix('/')
    } else if paths_equal_normalized(&path_str, &root_str) {
        Some("")
    } else {
        let trimmed = root_str.trim_end_matches('/');
        let matches = path_str.as_bytes().get(trimmed.len()) == Some(&b'/')
            && path_str.is_char_boundary(trimmed.len())
            && if win_abs {
                path_str[..trimmed.len()].eq_ignore_ascii_case(trimmed)
            } else {
                &path_str[..trimmed.len()] == trimmed
            };
        matches.then(|| &path_str[trimmed.len() + 1..])
    };
    relative
        .filter(|rel| *rel != ".." && !rel.starts_with("../"))
        .map(PathBuf::from)
}

pub(crate) fn relative_path(root: &Path, path: &str) -> String {
    let norm = normalize_path_text(path);
    if !is_normalized_absolute(&norm) {
        return norm.trim_start_matches("./").to_string();
    }
    let base = dir_of_path(root);
    match strip_root_prefix(Path::new(norm.as_ref()), base) {
        Some(rel) if rel.as_os_str().is_empty() => ".".into(),
        Some(rel) => display_path(&rel),
        None => norm.into_owned(),
    }
}

/// Walk `steps` parent directories upward from `start` without escaping `boundary_root`
/// (when `start` is within a non-empty `boundary_root`).
pub(crate) fn walk_up_within_root(
    start: &Path,
    boundary_root: &Path,
    steps: usize,
) -> Option<PathBuf> {
    let mut dir = normalize_lookup_path(start);
    let normalized_root = normalize_lookup_path(boundary_root);
    let clamp = !normalized_root.as_os_str().is_empty() && dir.starts_with(&normalized_root);
    for _ in 0..steps {
        if (clamp && dir == normalized_root) || !dir.pop() {
            return None;
        }
    }
    Some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths_globs_and_remote_urls() {
        for (raw, norm, stripped) in [
            (r"\\?\C:\project\src", "C:/project/src", r"C:\project\src"),
            (
                r"\\?\UNC\server\share\src",
                "//server/share/src",
                r"\\server\share\src",
            ),
            (r"src\中文\测试.rs", "src/中文/测试.rs", r"src\中文\测试.rs"),
        ] {
            assert_eq!(normalize_path_text(raw), norm);
            assert_eq!(
                strip_verbatim_prefix(Path::new(raw)),
                PathBuf::from(stripped)
            );
        }
        assert_eq!(normalize_glob_pattern(r"./src\core/**/"), "src/core/**");
        assert_eq!(normalize_glob_pattern("/"), "");
        assert_eq!(normalize_control_path("././src\\foo.rs/"), "src/foo.rs");
        assert_eq!(
            normalize_lookup_path(Path::new("a/../../shared/utils.ts")),
            PathBuf::from("../shared/utils.ts")
        );

        for url in [
            "https://github.com/org/repo.git/",
            "https://user:p@ss@GitHub.COM:443/org/repo.git",
            "git@GitHub.com:org/repo",
            "ssh://git@github.com:22/org/repo.git",
            "git://github.com/org/repo.git",
        ] {
            assert_eq!(canonicalize_remote_url(url), "github.com/org/repo", "{url}");
        }
        assert_eq!(
            canonicalize_remote_url("ssh://git@git.internal:2222/team/app.git"),
            "git.internal:2222/team/app"
        );
        assert_eq!(
            canonicalize_remote_url(r"C:\work\myrepo.git"),
            "C:/work/myrepo"
        );
    }

    #[test]
    fn strips_root_prefixes_and_resolves_rust_module_and_crate_scopes() {
        for (path, root, expected) in [
            (
                r"\\?\C:\Repo\.\tmp\..\src\a.rs",
                "c:/repo/",
                Some("src/a.rs"),
            ),
            (r"C:\Repo2\a.rs", r"C:\Repo", None),
            (
                r"\\?\UNC\server\share\sub\a.rs",
                "//SERVER/SHARE",
                Some("sub/a.rs"),
            ),
            ("/repo/src/a.rs", "/repo", Some("src/a.rs")),
            ("/Repo/src/a.rs", "/repo", None),
            ("../outside.rs", ".", None),
            ("../inside/a.rs", "..", Some("inside/a.rs")),
        ] {
            assert_eq!(
                strip_root_prefix(Path::new(path), Path::new(root)),
                expected.map(PathBuf::from),
                "{path} | {root}"
            );
        }
        assert_eq!(relative_path(Path::new("/"), "/"), ".");
        assert_eq!(
            relative_path(Path::new(r"c:\work\repo"), r"C:\Work\Repo\src\main.rs"),
            "src/main.rs"
        );
        assert!(paths_equal_normalized("C:/Repo/a.rs", "c:/repo/A.rs"));
        assert!(!paths_equal_normalized("/Repo/a.rs", "/repo/a.rs"));

        assert_eq!(
            rust_module_subtree_prefix("src/foo/mod.rs").as_deref(),
            Some("src/foo/")
        );
        assert_eq!(
            rust_module_subtree_prefix("src/foo.rs").as_deref(),
            Some("src/foo/")
        );
        assert_eq!(rust_module_subtree_prefix("src/foo.ts"), None);

        let files = ["crates/core/src/lib.rs", "lib.rs"];
        let has = |p: &str| files.contains(&p);
        assert_eq!(
            rust_crate_source_root("crates/core/src/a/b.rs", has),
            "crates/core/src"
        );
        assert_eq!(rust_crate_source_root("sub/child.rs", has), ".");
        assert_eq!(
            rust_ancestor_scope_target("src/direct.rs", 1, &[], "src", |_| false),
            RustScopeTarget::CrateRoot
        );
        let segs = |xs: &[&str]| xs.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            resolve_rust_restricted_scope("src/a/b.rs", &segs(&["super", "super"]), "src", |_| {
                false
            }),
            Some(RustScopeTarget::CrateRoot)
        );
        assert_eq!(
            resolve_rust_restricted_scope("src/a/b.rs", &segs(&["crate", "a"]), "src", |_| false),
            Some(RustScopeTarget::ScopedDir("src/a".into()))
        );
    }
}
