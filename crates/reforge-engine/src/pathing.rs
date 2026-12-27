use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

pub(crate) fn normalize_path_text(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    if normalized.len() >= 8 && normalized[..8].eq_ignore_ascii_case("//?/unc/") {
        format!("//{}", &normalized[8..])
    } else if let Some(rest) = normalized.strip_prefix("//?/") {
        rest.to_string()
    } else {
        normalized
    }
}

pub(crate) fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if text.len() >= 8 && text[..8].eq_ignore_ascii_case(r"\\?\unc\") {
        PathBuf::from(format!(r"\\{}", &text[8..]))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

pub(crate) fn display_path(path: &Path) -> String {
    normalize_path_text(&path.to_string_lossy())
}

/// Identifies the logical repository independently of its checkout directory.
pub(crate) fn workspace_identity(root: &Path) -> String {
    let root = strip_verbatim_prefix(root);
    let identity = git(&root, &["config", "--get", "remote.origin.url"])
        .or_else(|| {
            git(&root, &["rev-parse", "--show-toplevel"]).and_then(|top| {
                Path::new(&top)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
        })
        .unwrap_or_else(|| {
            root.file_name()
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
}
