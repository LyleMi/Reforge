use std::collections::BTreeSet;

use crate::lang::{LanguageFamily, adapter_for_path};

use super::resources_sql::extract_sql_resources;
use super::{FileContext, is_outside_quotes, strip_code_line_literals_and_comments_for_family};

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

pub(crate) const TENANT_SCOPE_COLUMNS: &[&str] = &[
    "org_id",
    "organization_id",
    "tenant_id",
    "account_id",
    "workspace_id",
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

const OPEN_CALL_MARKERS: &[&str] = &[
    "open(",
    "fopen(",
    "file.open(",
    "fs.open(",
    "openoptions",
];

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ResourceKind {
    SqlTable,
    StateFile,
    EnvVar,
}

impl ResourceKind {
    pub(crate) const fn prefix(self) -> &'static str {
        match self {
            Self::SqlTable => "sql_table",
            Self::StateFile => "file",
            Self::EnvVar => "env",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum AccessMode {
    Read,
    Write,
}

#[derive(Debug, Clone)]
pub(crate) struct ResourceAccess {
    pub(crate) kind: ResourceKind,
    pub(crate) name: String,
    pub(crate) access: AccessMode,
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) filter_columns: BTreeSet<String>,
}

impl ResourceAccess {
    pub(crate) fn canonical_id(&self) -> String {
        format!("{}:{}", self.kind.prefix(), self.name)
    }
}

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
    let lower = trimmed.to_ascii_lowercase();
    if !STATE_FILE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
        return None;
    }
    let basename = lower.rsplit('/').next().unwrap_or(&lower);
    if basename.len() < 6 || IGNORED_FILE_NAMES.contains(&basename) {
        return None;
    }
    let stem = basename.split('.').next().unwrap_or("");
    if stem.len() < 2 {
        return None;
    }
    Some(basename.to_string())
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
    if !super::is_upper_snake_ident(name, 3, 64, false) {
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

pub(crate) fn first_quoted_literal(text: &str) -> Option<String> {
    first_quoted_literal_with_end(text).map(|(literal, _)| literal)
}

fn first_quoted_literal_with_end(text: &str) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let start = bytes.iter().position(|b| matches!(b, b'"' | b'\''))?;
    read_quoted_span(text, bytes, start, bytes[start])
}

pub(crate) fn quoted_literals(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            i += 1;
            continue;
        }
        if let Some((literal, next_idx)) = read_quoted_span(text, bytes, i, quote) {
            out.push(literal);
            i = next_idx;
        } else {
            break;
        }
    }
    out
}

pub(super) fn read_quoted_span(
    text: &str,
    bytes: &[u8],
    start_quote: usize,
    quote: u8,
) -> Option<(String, usize)> {
    let mut cursor = start_quote + 1;
    while cursor < bytes.len() {
        if bytes[cursor] == b'\\' {
            cursor += 2;
            continue;
        }
        if bytes[cursor] == quote {
            return Some((text[start_quote + 1..cursor].to_string(), cursor + 1));
        }
        cursor += 1;
    }
    None
}
