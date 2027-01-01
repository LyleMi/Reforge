use std::path::{Path, PathBuf};

use super::{display_path, normalize_lookup_path};

pub(crate) fn is_rust_crate_root_file(file_name: &str) -> bool {
    matches!(file_name, "lib.rs" | "main.rs")
}

pub(crate) fn rust_module_subtree_prefix(rel_path: &str) -> Option<String> {
    if !rel_path.ends_with(".rs") {
        return None;
    }
    let dir = display_path(&rust_module_directory(Path::new(rel_path), |_| false));
    Some(if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    })
}

/// Returns whether `other_path` lies within the Rust module subtree rooted at `decl_path`
/// (with precomputed `subtree_prefix` from `rust_module_subtree_prefix(decl_path)`).
pub(crate) fn rust_subtree_contains_file(
    decl_path: &str,
    subtree_prefix: &str,
    other_path: &str,
) -> bool {
    decl_path == other_path
        || if subtree_prefix.is_empty() {
            other_path.ends_with(".rs")
        } else {
            other_path.ends_with(".rs") && other_path.starts_with(subtree_prefix)
        }
}

fn is_cargo_multi_target_dir(dir: &Path, has_path: &impl Fn(&Path) -> bool) -> bool {
    let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if has_path(&dir.join("mod.rs")) {
        return false;
    }
    let parent_is_src = dir
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        == Some("src");
    match name {
        "bin" => parent_is_src && !has_path(&dir.with_extension("rs")),
        "examples" | "tests" | "benches" => {
            !parent_is_src
                && !dir
                    .ancestors()
                    .skip(1)
                    .any(|a| has_path(&a.join("lib.rs")) || has_path(&a.join("main.rs")))
        }
        _ => false,
    }
}

pub(crate) fn rust_module_directory(path: &Path, has_path: impl Fn(&Path) -> bool) -> PathBuf {
    let norm = normalize_lookup_path(path);
    let parent = norm.parent().unwrap_or_else(|| Path::new(""));
    if is_cargo_multi_target_dir(parent, &has_path) {
        return parent.to_path_buf();
    }
    match norm.file_name().and_then(|n| n.to_str()) {
        Some("mod.rs" | "lib.rs" | "main.rs") => parent.to_path_buf(),
        _ => norm
            .file_stem()
            .and_then(|s| s.to_str())
            .map_or_else(|| parent.to_path_buf(), |stem| parent.join(stem)),
    }
}

pub(crate) fn rust_crate_root(
    source_path: &Path,
    has_path: impl Fn(&Path) -> bool,
    default_root: &Path,
) -> PathBuf {
    let norm = normalize_lookup_path(source_path);
    let mut src_dir: Option<PathBuf> = None;
    for ancestor in norm.ancestors().skip(1) {
        if ancestor.as_os_str().is_empty() {
            let nested_src = src_dir
                .as_ref()
                .and_then(|s| s.parent())
                .is_some_and(|p| !p.as_os_str().is_empty());
            if !nested_src && (has_path(Path::new("lib.rs")) || has_path(Path::new("main.rs"))) {
                return PathBuf::new();
            }
            break;
        }
        if has_path(&ancestor.join("lib.rs"))
            || has_path(&ancestor.join("main.rs"))
            || is_cargo_multi_target_dir(ancestor, &has_path)
        {
            return ancestor.to_path_buf();
        }
        if src_dir.is_none()
            && ancestor.file_name().and_then(|n| n.to_str()) == Some("src")
            && !has_path(&ancestor.join("mod.rs"))
            && !has_path(&ancestor.with_extension("rs"))
        {
            src_dir = Some(ancestor.to_path_buf());
        }
    }
    src_dir.unwrap_or_else(|| normalize_lookup_path(default_root))
}

pub(crate) fn rust_crate_source_root(
    rel_path: &str,
    has_rel_file: impl Fn(&str) -> bool,
) -> String {
    let root = rust_crate_root(
        Path::new(rel_path),
        |c| has_rel_file(&display_path(c)),
        Path::new("."),
    );
    let text = display_path(&root);
    if text.is_empty() { ".".into() } else { text }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RustScopeTarget {
    CrateRoot,
    SelfModule,
    ScopedDir(String),
}

impl RustScopeTarget {
    /// Returns whether `rel_path` belongs to `scope_dir` (either as `{scope_dir}.rs` or
    /// under `{scope_dir}/...`).
    pub(crate) fn contains_rust_file(scope_dir: &str, rel_path: &str) -> bool {
        scope_dir == "."
            || rel_path
                .strip_prefix(scope_dir)
                .is_some_and(|rest| rest.starts_with('/') || rest == ".rs")
    }
}

pub(crate) fn rust_ancestor_scope_target(
    rel_path: &str,
    up_levels: usize,
    trailing: &[&str],
    crate_root: &str,
    has_rel_file: impl Fn(&str) -> bool,
) -> RustScopeTarget {
    let base_dir = display_path(&rust_module_directory(Path::new(rel_path), |c| {
        has_rel_file(&display_path(c))
    }));
    let mut parts: Vec<&str> = base_dir.split('/').filter(|p| !p.is_empty()).collect();
    let min_len = if crate_root == "." {
        0
    } else {
        crate_root.split('/').filter(|p| !p.is_empty()).count()
    };
    parts.truncate(parts.len().saturating_sub(up_levels).max(min_len));
    parts.extend(trailing.iter().copied());
    let scope_dir = if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    };
    if scope_dir == crate_root {
        RustScopeTarget::CrateRoot
    } else {
        RustScopeTarget::ScopedDir(scope_dir)
    }
}

fn join_crate_root(crate_root: &str, segments: &[&str]) -> String {
    let rest = segments.join("/");
    if crate_root == "." {
        rest
    } else {
        format!("{crate_root}/{rest}")
    }
}

pub(crate) fn resolve_rust_restricted_scope(
    rel_path: &str,
    segments: &[String],
    crate_root: &str,
    has_rel_file: impl Fn(&str) -> bool,
) -> Option<RustScopeTarget> {
    let segs: Vec<&str> = segments.iter().map(String::as_str).collect();
    match *segs.first()? {
        "crate" if segs.len() == 1 => Some(RustScopeTarget::CrateRoot),
        "crate" => Some(RustScopeTarget::ScopedDir(join_crate_root(
            crate_root,
            &segs[1..],
        ))),
        "self" if segs.len() == 1 => Some(RustScopeTarget::SelfModule),
        "self" => Some(rust_ancestor_scope_target(
            rel_path,
            0,
            &segs[1..],
            crate_root,
            has_rel_file,
        )),
        "super" => {
            let up = segs.iter().take_while(|&&s| s == "super").count();
            Some(rust_ancestor_scope_target(
                rel_path,
                up,
                &segs[up..],
                crate_root,
                has_rel_file,
            ))
        }
        _ => Some(RustScopeTarget::ScopedDir(join_crate_root(
            crate_root, &segs,
        ))),
    }
}
