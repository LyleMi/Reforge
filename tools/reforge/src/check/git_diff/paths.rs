use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub(super) fn normalize_explicit_path(canonical_root: &Path, raw: &Path) -> Result<String> {
    let cwd = std::env::current_dir().context("failed to read current directory")?;
    let cwd = std::fs::canonicalize(&cwd).unwrap_or(cwd);
    let candidates = if raw.is_absolute() {
        vec![raw.to_path_buf()]
    } else {
        vec![cwd.join(raw), canonical_root.join(raw)]
    };
    for candidate in &candidates {
        let resolved = resolve_best_effort(candidate);
        if let Ok(stripped) = resolved.strip_prefix(canonical_root) {
            return Ok(super::normalize_rel_path(&stripped.to_string_lossy()));
        }
    }
    bail!(
        "explicit path {} is outside target root {}; pass a path under the checked root",
        raw.display(),
        canonical_root.display()
    )
}

fn resolve_best_effort(path: &Path) -> PathBuf {
    let lexical = lexical_normalize(path);
    if let Ok(canonical) = std::fs::canonicalize(&lexical) {
        return canonical;
    }
    let mut suffix = Vec::new();
    let mut current = lexical.as_path();
    loop {
        if let Ok(canonical) = std::fs::canonicalize(current) {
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
    let inner = &trimmed[1..trimmed.len() - 1];
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}
