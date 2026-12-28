use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub(crate) fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

pub(crate) fn canonicalize_clean(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(strip_verbatim_prefix)
}

pub(super) fn normalize_explicit_path(canonical_root: &Path, raw: &Path) -> Result<String> {
    let root = strip_verbatim_prefix(canonical_root.to_path_buf());
    let cwd = std::env::current_dir().context("failed to read current directory")?;
    let cwd = canonicalize_clean(&cwd).unwrap_or_else(|_| strip_verbatim_prefix(cwd));
    let candidates = if raw.is_absolute() {
        vec![raw.to_path_buf()]
    } else {
        vec![cwd.join(raw), root.join(raw)]
    };
    for candidate in &candidates {
        let resolved = resolve_best_effort(candidate);
        if let Ok(stripped) = resolved.strip_prefix(&root) {
            return Ok(super::normalize_rel_path(&stripped.to_string_lossy()));
        }
    }
    bail!(
        "explicit path {} is outside target root {}; pass a path under the checked root",
        raw.display(),
        root.display()
    )
}

pub(crate) fn resolve_best_effort(path: &Path) -> PathBuf {
    let lexical = lexical_normalize(&strip_verbatim_prefix(path.to_path_buf()));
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
    use std::path::Component;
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
