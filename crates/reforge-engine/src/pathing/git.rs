use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use super::{dir_of_path, strip_verbatim_prefix};

fn git_working_dir(root: &Path) -> PathBuf {
    let cleaned = strip_verbatim_prefix(root);
    dir_of_path(&cleaned).to_path_buf()
}

pub(crate) fn git_path(directory: &Path, args: &[&str]) -> Option<PathBuf> {
    let path = PathBuf::from(git_stdout(directory, args)?);
    Some(if path.is_absolute() {
        path
    } else {
        directory.join(path)
    })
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
        reforge_schema::normalize_slashes(identity.trim_end_matches(".git")).as_bytes(),
    ));
    format!("rw5-{}", &hash[..20])
}

pub(crate) fn canonicalize_remote_url(raw: &str) -> String {
    let mut norm = reforge_schema::normalize_slashes(raw.trim()).into_owned();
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
        && !reforge_schema::is_windows_drive_prefix(norm)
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
