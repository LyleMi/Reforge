use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

pub(crate) fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    reforge_engine::api::strip_verbatim_prefix(&path)
}

pub(crate) fn canonicalize_clean(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(|p| reforge_engine::api::strip_verbatim_prefix(&p))
}

pub(crate) fn resolve_best_effort(path: &Path) -> PathBuf {
    let stripped = reforge_engine::api::strip_verbatim_prefix(path);
    let anchored = if stripped.is_absolute() {
        stripped
    } else {
        std::env::current_dir()
            .map(|cwd| reforge_engine::api::strip_verbatim_prefix(&cwd).join(&stripped))
            .unwrap_or(stripped)
    };
    let lexical = lexical_normalize(&anchored);
    if let Ok(canonical) = canonicalize_clean(&lexical) {
        return canonical;
    }
    let mut suffix = Vec::new();
    let mut current = lexical.as_path();
    loop {
        if let Ok(canonical) = canonicalize_clean(current) {
            let mut resolved = canonical;
            for part in suffix.iter().rev() {
                resolved.push(part);
            }
            return resolved;
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                suffix.push(name.to_os_string());
                current = parent;
            }
            _ => return lexical,
        }
    }
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

pub(super) fn normalize_explicit_path(canonical_root: &Path, raw: &Path) -> Result<String> {
    let root = reforge_engine::api::strip_verbatim_prefix(canonical_root);
    let cwd = std::env::current_dir().context("failed to read current directory")?;
    let cwd = canonicalize_clean(&cwd)
        .unwrap_or_else(|_| reforge_engine::api::strip_verbatim_prefix(&cwd));
    let candidates = if raw.is_absolute() {
        vec![raw.to_path_buf()]
    } else {
        vec![cwd.join(raw), root.join(raw)]
    };
    for candidate in &candidates {
        let resolved = resolve_best_effort(candidate);
        if let Ok(stripped) = resolved.strip_prefix(&root) {
            return Ok(normalize_rel_path(&stripped.to_string_lossy()));
        }
    }
    bail!(
        "explicit path {} is outside target root {}; pass a path under the checked root",
        raw.display(),
        root.display()
    )
}

pub(super) fn split_quoted_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in text.chars() {
        if escaped {
            current.push('\\');
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => {
                in_quotes = !in_quotes;
                current.push(ch);
            }
            ch if ch.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

pub(super) fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if !(trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2) {
        return trimmed.to_string();
    }
    let inner = &trimmed.as_bytes()[1..trimmed.len() - 1];
    let mut out = Vec::with_capacity(inner.len());
    let mut idx = 0;
    while idx < inner.len() {
        if inner[idx] != b'\\' {
            out.push(inner[idx]);
            idx += 1;
            continue;
        }
        idx += 1;
        if idx >= inner.len() {
            out.push(b'\\');
            break;
        }
        if idx + 2 < inner.len()
            && is_octal_digit(inner[idx])
            && is_octal_digit(inner[idx + 1])
            && is_octal_digit(inner[idx + 2])
        {
            let byte = ((inner[idx] - b'0') << 6)
                | ((inner[idx + 1] - b'0') << 3)
                | (inner[idx + 2] - b'0');
            out.push(byte);
            idx += 3;
            continue;
        }
        match inner[idx] {
            b'a' => out.push(0x07),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0C),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'v' => out.push(0x0B),
            b'"' => out.push(b'"'),
            b'\\' => out.push(b'\\'),
            other => {
                out.push(b'\\');
                out.push(other);
            }
        }
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_octal_digit(byte: u8) -> bool {
    (b'0'..=b'7').contains(&byte)
}

pub(in crate::check) fn normalize_rel_path(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    while let Some(stripped) = normalized.strip_prefix("./") {
        normalized = stripped.to_string();
    }
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
}

pub(super) fn join_scan_relative(scan_relative: &str, rel: &str) -> String {
    if scan_relative.is_empty() {
        rel.to_string()
    } else {
        format!("{scan_relative}/{rel}")
    }
}

pub(super) fn relative_to_base(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

pub(super) fn strip_scan_prefix(git_relative: &str, scan_relative: &str) -> Option<String> {
    let normalized = normalize_rel_path(git_relative);
    if scan_relative.is_empty() {
        return Some(normalized);
    }
    let scan_norm = normalize_rel_path(scan_relative);
    let prefix = format!("{scan_norm}/");
    if let Some(rest) = normalized.strip_prefix(&prefix) {
        return Some(normalize_rel_path(rest));
    }
    if normalized == scan_norm {
        return Some(
            Path::new(&normalized)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or(normalized),
        );
    }
    None
}

pub(crate) fn try_resolve_git_root(target: &Path) -> Result<Option<PathBuf>> {
    let dir = if target.is_file() {
        target.parent().unwrap_or(target)
    } else {
        target
    };
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .context("failed to run git rev-parse")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.to_ascii_lowercase().contains("not a git repository") {
            return Ok(None);
        }
        bail!(
            "git rev-parse --show-toplevel failed for {}: {}",
            target.display(),
            stderr.trim()
        );
    }
    let raw = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    Ok(Some(
        canonicalize_clean(&raw).unwrap_or_else(|_| strip_verbatim_prefix(raw)),
    ))
}

pub(super) fn resolve_git_root(target: &Path) -> Result<PathBuf> {
    match try_resolve_git_root(target)? {
        Some(root) => Ok(root),
        None => bail!(
            "target {} is not inside a git repository; pass --files <PATH> to check explicit files without git",
            target.display()
        ),
    }
}

pub(crate) fn git_status_porcelain(git_root: &Path) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["status", "--porcelain"])
        .output()
        .context("failed to run git status")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git status --porcelain failed: {}", stderr.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(super) fn git_has_head(git_root: &Path) -> Result<bool> {
    let output = Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .output()
        .context("failed to run git rev-parse HEAD")?;
    Ok(output.status.success())
}

pub(super) fn git_object_exists(git_root: &Path, spec: &str) -> Result<bool> {
    let output = Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["cat-file", "-e", spec])
        .output()
        .context("failed to run git cat-file")?;
    Ok(output.status.success())
}

pub(super) fn git_show(git_root: &Path, spec: &str) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["show", "--end-of-options", spec])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(super) fn git_merge_base(git_root: &Path, left: &str, right: &str) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["merge-base", "--end-of-options", left, right])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|value| !value.is_empty())
}

pub(super) fn run_git_scoped(
    git_root: &Path,
    args: &[&str],
    scan_relative: &str,
) -> Result<String> {
    let paths: Vec<&str> = if scan_relative.is_empty() {
        Vec::new()
    } else {
        vec![scan_relative]
    };
    run_git_with_paths(git_root, args, &paths)
}

pub(super) fn run_git_with_paths(git_root: &Path, args: &[&str], paths: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    command
        .arg("-c")
        .arg("core.quotepath=false")
        .arg("-c")
        .arg("diff.external=")
        .arg("-c")
        .arg("diff.noprefix=false")
        .arg("-c")
        .arg("diff.mnemonicPrefix=false")
        .arg("-C")
        .arg(git_root)
        .args(args);
    if !paths.is_empty() {
        command.arg("--").args(paths);
    }
    let output = command.output().context("failed to run git")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git {} failed: {}", args.join(" "), stderr.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_git_octal_utf8_and_standard_escapes() {
        assert_eq!(unquote_git_path(r#""caf\303\251.py""#), "café.py");
        assert_eq!(
            unquote_git_path(r#""b/dir\tname/\"quoted\"\\file.rs""#),
            "b/dir\tname/\"quoted\"\\file.rs"
        );
        assert_eq!(unquote_git_path("plain/path.py"), "plain/path.py");
    }

    #[test]
    fn strips_windows_verbatim_prefixes() {
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\C:\repo\src\lib.rs")),
            PathBuf::from(r"C:\repo\src\lib.rs")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\repo")),
            PathBuf::from(r"\\server\share\repo")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from("/tmp/repo")),
            PathBuf::from("/tmp/repo")
        );
    }
}
