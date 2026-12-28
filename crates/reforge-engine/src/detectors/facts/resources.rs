use std::collections::BTreeSet;

use crate::lang::{LanguageFamily, adapter_for_path};

use super::context::{
    AccessMode, FileContext, ResourceAccess, ResourceKind, first_quoted_literal_with_end,
    is_outside_quotes, is_upper_snake_ident, quoted_literals,
    strip_code_line_literals_and_comments_for_family,
};
use super::resources_sql::extract_sql_resources;

const STATE_FILE_EXTENSIONS: &[&str] = &[
    ".json", ".yaml", ".yml", ".toml", ".db", ".sqlite", ".sqlite3", ".lock",
];

const IGNORED_FILE_NAMES: &[&str] = &[
    "package.json",
    "package-lock.json",
    "tsconfig.json",
    "cargo.toml",
    "cargo.lock",
    "pyproject.toml",
    "poetry.lock",
    "reforge.toml",
];

const WRITE_VERBS: &[&str] = &[
    "write_text",
    "write_bytes",
    "write_file",
    "writefile",
    "write_json",
    "json.dump",
    "yaml.dump",
    "fs::write",
    "save_json",
];

const OPEN_CALL_MARKERS: &[&str] = &["open(", "fopen(", "file.open(", "fs.open(", "openoptions"];

const OPEN_WRITE_MODES: &[&str] = &["w", "wb", "w+", "wb+", "a", "ab", "a+", "ab+", "x", "xb"];

const IO_CONTEXT_VERBS: &[&str] = &[
    "open(",
    "read_text",
    "read_bytes",
    "read_file",
    "readfile",
    "read_to_string",
    "load_json",
    "json.load",
    "yaml.safe_load",
    "toml.load",
    "path(",
    "pathlib",
    "os.path.",
    "fs::",
    "join(",
    "exists(",
    "is_file(",
];

pub(crate) fn extract_file_resources(ctx: &FileContext<'_>, out: &mut Vec<ResourceAccess>) {
    let family = adapter_for_path(&ctx.source.path).map(|adapter| adapter.family);
    extract_sql_resources(ctx, family, out);
    extract_state_file_resources(ctx, family, out);
    extract_env_resources(ctx, family, out);
}

fn extract_state_file_resources(
    ctx: &FileContext<'_>,
    family: Option<LanguageFamily>,
    out: &mut Vec<ResourceAccess>,
) {
    for (index, line) in ctx.lines.iter().enumerate() {
        if let Some(access_mode) = classify_io_line(line, family) {
            push_state_file_hits(ctx.path, index + 1, line.trim(), access_mode, out);
        }
    }
}

fn classify_io_line(line: &str, family: Option<LanguageFamily>) -> Option<AccessMode> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with(['#', '/', '*', '@'])
        || trimmed.contains("router.get(")
        || trimmed.contains("app.get(")
    {
        return None;
    }
    let code_lower =
        strip_code_line_literals_and_comments_for_family(trimmed, family).to_ascii_lowercase();
    if WRITE_VERBS.iter().any(|verb| code_lower.contains(verb))
        || open_call_uses_write_mode(trimmed, &code_lower)
    {
        return Some(AccessMode::Write);
    }
    IO_CONTEXT_VERBS
        .iter()
        .any(|verb| code_lower.contains(verb))
        .then_some(AccessMode::Read)
}

fn open_call_uses_write_mode(trimmed: &str, code_lower: &str) -> bool {
    if !OPEN_CALL_MARKERS
        .iter()
        .any(|marker| code_lower.contains(marker))
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    for marker in OPEN_CALL_MARKERS {
        let Some(pos) = lower.find(marker) else {
            continue;
        };
        if !is_outside_quotes(trimmed, pos) {
            continue;
        }
        let args = extract_paren_arguments(&trimmed[pos + marker.len()..]);
        for literal in quoted_literals(args) {
            let mode = literal.trim().to_ascii_lowercase();
            if OPEN_WRITE_MODES.contains(&mode.as_str()) {
                return true;
            }
        }
    }
    false
}

fn extract_paren_arguments(after_open_paren: &str) -> &str {
    let mut depth = 1usize;
    let mut quote: Option<u8> = None;
    let bytes = after_open_paren.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(_) if b == b'\\' => {
                i += 2;
                continue;
            }
            Some(q) if b == q => quote = None,
            None if matches!(b, b'"' | b'\'') => quote = Some(b),
            None if b == b'(' => depth += 1,
            None if b == b')' => {
                depth -= 1;
                if depth == 0 {
                    return &after_open_paren[..i];
                }
            }
            _ => {}
        }
        i += 1;
    }
    after_open_paren
}

fn push_state_file_hits(
    path: &str,
    line_no: usize,
    trimmed: &str,
    access: AccessMode,
    out: &mut Vec<ResourceAccess>,
) {
    for name in quoted_literals(trimmed)
        .into_iter()
        .filter_map(|literal| normalize_state_file_name(&literal))
    {
        out.push(ResourceAccess {
            kind: ResourceKind::StateFile,
            name,
            access,
            path: path.to_string(),
            line: line_no,
            filter_columns: BTreeSet::new(),
        });
    }
}

fn normalize_state_file_name(literal: &str) -> Option<String> {
    let trimmed = literal.trim();
    if trimmed.contains([' ', '\t', '\n', '*', '?', '{', '}', ':']) || trimmed.starts_with("http") {
        return None;
    }
    let normalized_slashes = trimmed.replace('\\', "/").to_ascii_lowercase();
    if !STATE_FILE_EXTENSIONS
        .iter()
        .any(|ext| normalized_slashes.ends_with(ext))
    {
        return None;
    }
    let mut parts = Vec::new();
    for segment in normalized_slashes.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            if parts.last().is_some_and(|prev: &&str| *prev != "..") {
                parts.pop();
            } else {
                parts.push("..");
            }
        } else {
            parts.push(segment);
        }
    }
    let basename = *parts.last()?;
    if basename.len() < 6 || IGNORED_FILE_NAMES.contains(&basename) {
        return None;
    }
    let stem = basename.split('.').next().unwrap_or("");
    if stem.len() < 2 {
        return None;
    }
    Some(parts.join("/"))
}

fn extract_env_resources(
    ctx: &FileContext<'_>,
    family: Option<LanguageFamily>,
    out: &mut Vec<ResourceAccess>,
) {
    for (index, line) in ctx.lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', '/', '*']) {
            continue;
        }
        let active = strip_env_trailing_comment(trimmed, family);
        if let Some((name, access)) = extract_env_var_on_line(active) {
            out.push(ResourceAccess {
                kind: ResourceKind::EnvVar,
                name,
                access,
                path: ctx.path.to_string(),
                line: index + 1,
                filter_columns: BTreeSet::new(),
            });
        }
    }
}

fn strip_env_trailing_comment(line: &str, family: Option<LanguageFamily>) -> &str {
    let hash_comments = matches!(
        family,
        None | Some(
            LanguageFamily::Python
                | LanguageFamily::Ruby
                | LanguageFamily::Bash
                | LanguageFamily::PowerShell
                | LanguageFamily::Php
        )
    );
    let dash_comments = family == Some(LanguageFamily::Lean);
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(_) if b == b'\\' => {
                i += 2;
                continue;
            }
            Some(q) if b == q => quote = None,
            None if (hash_comments && b == b'#')
                || (dash_comments && b == b'-' && bytes.get(i + 1) == Some(&b'-'))
                || (b == b'/' && bytes.get(i + 1) == Some(&b'/')) =>
            {
                return &line[..i];
            }
            None if matches!(b, b'"' | b'\'') => quote = Some(b),
            _ => {}
        }
        i += 1;
    }
    line
}

fn extract_env_var_on_line(line: &str) -> Option<(String, AccessMode)> {
    extract_call_env_var(line).or_else(|| extract_process_env_var(line))
}

fn extract_call_env_var(line: &str) -> Option<(String, AccessMode)> {
    for (marker, access) in [
        ("os.environ.get(", AccessMode::Read),
        ("os.environ.setdefault(", AccessMode::Write),
        ("os.getenv(", AccessMode::Read),
        ("os.putenv(", AccessMode::Write),
        ("std::env::var(", AccessMode::Read),
        ("env::var(", AccessMode::Read),
        ("os.Getenv(", AccessMode::Read),
        ("os.Setenv(", AccessMode::Write),
        ("std::env::set_var(", AccessMode::Write),
        ("os.environ[", AccessMode::Read),
    ] {
        let Some(pos) = line.find(marker) else {
            continue;
        };
        if !is_outside_quotes(line, pos) {
            continue;
        }
        let tail = &line[pos + marker.len()..];
        let (name, after_quote) = first_quoted_literal_with_end(tail)?;
        if !super::is_upper_snake_ident(&name, 3, 64, false) {
            return None;
        }
        let actual = if marker == "os.environ[" {
            classify_python_environ_subscript(&tail[after_quote..])
        } else {
            access
        };
        return Some((name, actual));
    }
    None
}

fn classify_python_environ_subscript(after_key_quote: &str) -> AccessMode {
    let Some(after_bracket) = after_key_quote.trim_start().strip_prefix(']') else {
        return AccessMode::Read;
    };
    let op = after_bracket.trim_start();
    if (op.starts_with('=') && !op.starts_with("==")) || op.starts_with("+=") {
        AccessMode::Write
    } else {
        AccessMode::Read
    }
}

fn extract_process_env_var(line: &str) -> Option<(String, AccessMode)> {
    let pos = line.find("process.env.")?;
    if !is_outside_quotes(line, pos) {
        return None;
    }
    let tail = &line[pos + "process.env.".len()..];
    let name = tail
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .next()?;
    if !is_upper_snake_ident(name, 3, 64, false) {
        return None;
    }
    let after = tail[name.len()..].trim_start();
    let access = if after.starts_with('=') && !after.starts_with("==") {
        AccessMode::Write
    } else {
        AccessMode::Read
    };
    Some((name.to_string(), access))
}

pub(crate) fn is_split_writers(writer_files: usize, writer_buckets: usize) -> bool {
    writer_files >= 2 && (writer_buckets >= 2 || writer_files >= 3)
}

pub(crate) fn is_split_state_readers(reader_buckets: usize) -> bool {
    reader_buckets >= 3
}
