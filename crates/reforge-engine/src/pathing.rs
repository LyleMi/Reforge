use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

pub(crate) fn normalize_glob_pattern(pattern: &str) -> String {
    let normalized = pattern.replace('\\', "/");
    let mut trimmed = normalized.as_str();
    while let Some(rest) = trimmed
        .strip_prefix('/')
        .or_else(|| trimmed.strip_prefix("./"))
    {
        trimmed = rest;
    }
    trimmed.trim_end_matches('/').to_string()
}

pub(crate) fn normalize_path_text(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    if normalized
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("//?/unc/"))
    {
        format!("//{}", &normalized[8..])
    } else if let Some(rest) = normalized.strip_prefix("//?/") {
        rest.to_owned()
    } else {
        normalized
    }
}

pub(crate) fn normalize_control_path(path: &str) -> String {
    let normalized = normalize_path_text(path);
    let mut trimmed = normalized.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.trim_end_matches('/').to_string()
}

pub(crate) fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if text
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case(r"\\?\unc\"))
    {
        PathBuf::from(format!(r"\\{}", &text[8..]))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

pub(crate) fn resolve_scan_root(path: &Path) -> Result<PathBuf> {
    let canonical = path
        .canonicalize()
        .with_context(|| format!("failed to resolve path {}", path.display()))?;
    Ok(strip_verbatim_prefix(&canonical))
}

pub(crate) fn display_path(path: &Path) -> String {
    normalize_path_text(&path.to_string_lossy())
}

/// Lexically normalize `.` and `..` path components without touching the filesystem.
pub(crate) fn normalize_lookup_path(path: &Path) -> PathBuf {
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

fn is_windows_drive(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/'
}

fn is_unc_path(path: &str) -> bool {
    path.starts_with("//") && path.as_bytes().get(2).is_some_and(|&b| b != b'/')
}

pub(crate) fn is_windows_absolute(path: &str) -> bool {
    is_windows_drive(path) || is_unc_path(path)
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

fn lexical_path_text(path: &Path) -> String {
    let text = normalize_path_text(&path.to_string_lossy());
    let (prefix, rest, has_root) = if is_windows_drive(&text) {
        (&text[..3], &text[3..], true)
    } else if is_unc_path(&text) {
        let mut parts = text[2..].splitn(3, '/');
        let server = parts.next().unwrap_or("");
        match parts.next().filter(|s| !s.is_empty()) {
            Some(share) => (
                &text[..3 + server.len() + share.len()],
                parts.next().unwrap_or(""),
                true,
            ),
            None => (&text[..2 + server.len()], "", true),
        }
    } else if let Some(after) = text.strip_prefix('/') {
        ("/", after.trim_start_matches('/'), true)
    } else {
        ("", text.as_str(), false)
    };

    let mut segs: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if segs.last().is_some_and(|&last| last != "..") {
                    segs.pop();
                } else if !has_root {
                    segs.push("..");
                }
            }
            other => segs.push(other),
        }
    }
    if segs.is_empty() {
        return prefix.to_string();
    }
    let joined = segs.join("/");
    if prefix.is_empty() || prefix.ends_with('/') {
        format!("{prefix}{joined}")
    } else {
        format!("{prefix}/{joined}")
    }
}

pub(crate) fn strip_root_prefix(path: &Path, root: &Path) -> Option<PathBuf> {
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
    let base = if root.is_file() {
        root.parent().unwrap_or(root)
    } else {
        root
    };
    match strip_root_prefix(Path::new(&norm), base) {
        Some(rel) if rel.as_os_str().is_empty() => ".".into(),
        Some(rel) => display_path(&rel),
        None => norm,
    }
}

fn git_working_dir(root: &Path) -> PathBuf {
    let cleaned = strip_verbatim_prefix(root);
    if cleaned.is_file() {
        cleaned.parent().unwrap_or(&cleaned).to_path_buf()
    } else {
        cleaned
    }
}

pub(crate) fn git_revision(root: &Path) -> Option<String> {
    git_stdout(&git_working_dir(root), &["rev-parse", "HEAD"])
}

/// Identifies the logical repository independently of its checkout directory and transport.
pub(crate) fn workspace_identity(root: &Path) -> String {
    let git_dir = git_working_dir(root);
    let identity = git_stdout(&git_dir, &["config", "--get", "remote.origin.url"])
        .map(|url| canonicalize_remote_url(&url))
        .or_else(|| {
            git_stdout(&git_dir, &["rev-parse", "--show-toplevel"]).and_then(|top| {
                Path::new(&top)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
        })
        .unwrap_or_else(|| {
            git_dir
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
    let hash = hex::encode(Sha256::digest(
        identity
            .trim_end_matches(".git")
            .replace('\\', "/")
            .as_bytes(),
    ));
    format!("rw5-{}", &hash[..20])
}

pub(crate) fn canonicalize_remote_url(raw: &str) -> String {
    let mut norm = raw.trim().replace('\\', "/");
    while let Some(stripped) = norm.trim_end_matches('/').strip_suffix(".git") {
        norm = stripped.to_string();
    }
    let norm = norm.trim_end_matches('/');

    let (host, path) = if let Some((scheme, rest)) = norm.split_once("://") {
        let scheme = scheme.to_ascii_lowercase();
        if scheme == "file" {
            return rest.trim_end_matches('/').to_string();
        }
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        (strip_default_port(host_port, &scheme), path)
    } else if let Some((left, right)) = norm.split_once(':')
        && !left.contains('/')
        && !(left.len() == 1 && left.as_bytes()[0].is_ascii_alphabetic())
    {
        (left.rsplit_once('@').map_or(left, |(_, h)| h), right)
    } else {
        return norm.to_string();
    };

    let host = host.to_ascii_lowercase();
    let path = path.trim_start_matches('/');
    if path.is_empty() {
        host
    } else {
        format!("{host}/{path}")
    }
}

fn strip_default_port<'a>(host_port: &'a str, scheme: &str) -> &'a str {
    let Some((host, port)) = host_port.rsplit_once(':') else {
        return host_port;
    };
    if host.contains(':') && !host.ends_with(']') {
        return host_port;
    }
    match (scheme, port) {
        ("ssh", "22") | ("https", "443") | ("http", "80") | ("git", "9418") => host,
        _ => host_port,
    }
}

pub(crate) fn git_stdout(dir: &Path, args: &[&str]) -> Option<String> {
    Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("LC_ALL", "C")
        .env("LANGUAGE", "C")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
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
