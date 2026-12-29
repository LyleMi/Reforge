use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

pub(crate) fn normalize_path_text(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    if normalized
        .as_bytes()
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"//?/unc/"))
    {
        format!("//{}", &normalized[8..])
    } else if let Some(rest) = normalized.strip_prefix("//?/") {
        rest.to_string()
    } else {
        normalized
    }
}

pub(crate) fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if text
        .as_bytes()
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(br"\\?\unc\"))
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

/// Lexically normalize `.` and `..` path components for deterministic lookup keys
/// without touching the filesystem.
pub(crate) fn normalize_lookup_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    let mut has_root = false;
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                has_root = true;
                normalized.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(
                    normalized.components().next_back(),
                    Some(Component::Normal(_))
                ) {
                    normalized.pop();
                } else if !has_root {
                    normalized.push(component.as_os_str());
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    normalized
}

pub(crate) fn relative_path(root: &Path, path: &str) -> String {
    let path = normalize_path_text(path);
    let is_windows_absolute = path.as_bytes().get(1) == Some(&b':') || path.starts_with("//");
    if !Path::new(&path).is_absolute() && !is_windows_absolute {
        return path.trim_start_matches("./").to_string();
    }
    let base = if root.is_file() {
        root.parent().unwrap_or(root)
    } else {
        root
    };
    let base = display_path(base).trim_end_matches('/').to_string();
    if path == base || (is_windows_absolute && path.eq_ignore_ascii_case(&base)) {
        return ".".into();
    }
    if let Some(suffix) = path
        .strip_prefix(&base)
        .and_then(|suffix| suffix.strip_prefix('/'))
    {
        return suffix.to_string();
    }
    if is_windows_absolute
        && path.len() > base.len()
        && path.is_char_boundary(base.len())
        && path[..base.len()].eq_ignore_ascii_case(&base)
        && path.as_bytes()[base.len()] == b'/'
    {
        return path[base.len() + 1..].to_string();
    }
    path
}

fn git_working_dir(root: &Path) -> PathBuf {
    let cleaned = strip_verbatim_prefix(root);
    if cleaned.is_file() {
        cleaned.parent().unwrap_or(&cleaned).to_path_buf()
    } else {
        cleaned
    }
}

/// Return the Git HEAD revision used by the public report target, if available.
///
/// Scope, configuration, policy, and per-rule evaluation provenance are
/// computed separately in `api::report::provenance`.
pub(crate) fn git_revision(root: &Path) -> Option<String> {
    git(&git_working_dir(root), &["rev-parse", "HEAD"])
}

/// Identifies the logical repository independently of its checkout directory
/// and remote transport (SSH, HTTPS, CI tokens).
pub(crate) fn workspace_identity(root: &Path) -> String {
    let root = strip_verbatim_prefix(root);
    let git_dir = git_working_dir(&root);
    let identity = git(&git_dir, &["config", "--get", "remote.origin.url"])
        .map(|url| canonicalize_remote_url(&url))
        .or_else(|| {
            git(&git_dir, &["rev-parse", "--show-toplevel"]).and_then(|top| {
                Path::new(&top)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
        })
        .unwrap_or_else(|| {
            git_dir
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
    let mut digest = Sha256::new();
    digest.update(
        identity
            .trim_end_matches(".git")
            .replace('\\', "/")
            .as_bytes(),
    );
    let hash = hex::encode(digest.finalize());
    format!("rw5-{}", &hash[..20])
}

pub(crate) fn canonicalize_remote_url(raw: &str) -> String {
    let mut normalized = raw.trim().replace('\\', "/");
    loop {
        let trimmed = normalized.trim_end_matches('/');
        if let Some(without_git) = trimmed.strip_suffix(".git") {
            normalized = without_git.to_string();
        } else {
            normalized = trimmed.to_string();
            break;
        }
    }

    if let Some((scheme, rest)) = normalized.split_once("://") {
        let scheme_lower = scheme.to_ascii_lowercase();
        if scheme_lower == "file" {
            return rest.trim_end_matches('/').to_string();
        }
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host_port = authority
            .rsplit_once('@')
            .map(|(_, host)| host)
            .unwrap_or(authority);
        let host = strip_default_port(host_port, &scheme_lower).to_ascii_lowercase();
        let path = path.trim_start_matches('/');
        return if path.is_empty() {
            host
        } else {
            format!("{host}/{path}")
        };
    }

    if let Some((left, right)) = normalized.split_once(':')
        && !left.contains('/')
        && !(left.len() == 1 && left.as_bytes()[0].is_ascii_alphabetic())
    {
        let host = left
            .rsplit_once('@')
            .map(|(_, host)| host)
            .unwrap_or(left)
            .to_ascii_lowercase();
        let path = right.trim_start_matches('/');
        return if path.is_empty() {
            host
        } else {
            format!("{host}/{path}")
        };
    }

    normalized
}

fn strip_default_port<'a>(host_port: &'a str, scheme: &str) -> &'a str {
    let Some((host, port)) = host_port.rsplit_once(':') else {
        return host_port;
    };
    // Avoid splitting an unbracketed IPv6 literal without a port.
    if host.contains(':') && !host.ends_with(']') {
        return host_port;
    }
    let is_default = matches!(
        (scheme, port),
        ("ssh", "22") | ("https", "443") | ("http", "80") | ("git", "9418")
    );
    if is_default { host } else { host_port }
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_drive_and_unc_verbatim_paths() {
        assert_eq!(normalize_path_text(r"\\?\C:\project\src"), "C:/project/src");
        assert_eq!(
            normalize_path_text(r"\\?\UNC\server\share\src"),
            "//server/share/src"
        );
        assert_eq!(
            normalize_path_text(r"\\?\unc\server\share\src"),
            "//server/share/src"
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\project\src")),
            PathBuf::from(r"C:\project\src")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\src")),
            PathBuf::from(r"\\server\share\src")
        );
    }

    #[test]
    fn normalizes_non_ascii_paths_with_multibyte_char_crossing_byte_eight() {
        for raw in ["src/中文.rs", "src/日本語.rs", r"src\中文\测试.rs"] {
            let expected = raw.replace('\\', "/");
            assert_eq!(normalize_path_text(raw), expected);
            assert_eq!(strip_verbatim_prefix(Path::new(raw)), PathBuf::from(raw));
        }
    }

    #[test]
    fn canonicalizes_ssh_https_and_ci_token_remote_urls_identically() {
        let variants = [
            "https://github.com/org/repo.git",
            "https://github.com/org/repo",
            "https://github.com/org/repo/",
            "https://github.com/org/repo.git/",
            "https://github.com:443/org/repo.git",
            "https://x-access-token:ghs_secret_123@github.com/org/repo.git",
            "https://user:p@ss@GitHub.COM/org/repo.git",
            "http://github.com:80/org/repo.git",
            "git@github.com:org/repo.git",
            "git@GitHub.com:org/repo",
            "ssh://git@github.com/org/repo.git",
            "ssh://git@github.com:22/org/repo.git",
            "git://github.com/org/repo.git",
        ];
        for url in variants {
            assert_eq!(
                canonicalize_remote_url(url),
                "github.com/org/repo",
                "failed for {url}"
            );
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
    fn makes_checkout_paths_relative_and_uses_forward_slashes() {
        let root = Path::new(r"C:\work\repo");
        assert_eq!(
            relative_path(root, r"C:\work\repo\src\main.rs"),
            "src/main.rs"
        );
        assert_eq!(
            relative_path(root, "already/relative.rs"),
            "already/relative.rs"
        );
        assert_eq!(
            relative_path(Path::new(r"c:\work\repo"), r"C:\Work\Repo\src\main.rs"),
            "src/main.rs"
        );
        assert_eq!(
            normalize_lookup_path(Path::new("../shared/utils.ts")),
            PathBuf::from("../shared/utils.ts")
        );
        assert_eq!(
            normalize_lookup_path(Path::new("a/../../shared/utils.ts")),
            PathBuf::from("../shared/utils.ts")
        );
        assert_eq!(
            normalize_lookup_path(Path::new("a/b/../c.rs")),
            PathBuf::from("a/c.rs")
        );
    }
}
