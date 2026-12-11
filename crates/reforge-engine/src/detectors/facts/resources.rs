use std::collections::BTreeSet;

use super::FileContext;

const SQL_STOP_TABLES: &[&str] = &[
    "select",
    "where",
    "values",
    "set",
    "from",
    "into",
    "join",
    "left",
    "right",
    "inner",
    "outer",
    "group",
    "order",
    "limit",
    "offset",
    "having",
    "union",
    "all",
    "distinct",
    "as",
    "on",
    "and",
    "or",
    "not",
    "null",
    "true",
    "false",
    "dual",
    "unnest",
    "lateral",
    "generate_series",
    "json_each",
    "jsonb_each",
    "information_schema",
    "pg_catalog",
];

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

const EXTRA_SCOPE_COLUMNS: &[&str] = &["owner_id", "user_id", "version"];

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
    "\"w\"",
    "'w'",
    "\"wb\"",
    "'wb'",
    "\"a\"",
    "'a'",
];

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
    extract_sql_resources(ctx, out);
    extract_state_file_resources(ctx, out);
    extract_env_resources(ctx, out);
}

fn extract_sql_resources(ctx: &FileContext<'_>, out: &mut Vec<ResourceAccess>) {
    for (index, line) in ctx.lines.iter().enumerate() {
        let lower = line.to_ascii_lowercase();
        let trimmed = lower.trim();
        if !is_sql_candidate(trimmed) {
            continue;
        }
        let window = sql_statement_window(&ctx.lines, index);
        let filters = extract_where_columns(&window);
        push_sql_line_accesses(
            SqlLine {
                path: ctx.path,
                line_no: index + 1,
                trimmed,
                window: &window,
                filters: &filters,
            },
            out,
        );
    }
}

struct SqlLine<'a> {
    path: &'a str,
    line_no: usize,
    trimmed: &'a str,
    window: &'a str,
    filters: &'a BTreeSet<String>,
}

fn is_sql_candidate(trimmed: &str) -> bool {
    !trimmed.is_empty() && !trimmed.starts_with(['#', '/', '*']) && looks_like_sql_line(trimmed)
}

fn push_sql_line_accesses(line: SqlLine<'_>, out: &mut Vec<ResourceAccess>) {
    let skip_from_read = line.trimmed.contains("delete from ");
    for (keyword, mode) in [
        ("insert into ", AccessMode::Write),
        ("update ", AccessMode::Write),
        ("delete from ", AccessMode::Write),
        ("from ", AccessMode::Read),
        ("join ", AccessMode::Read),
    ] {
        if keyword == "from " && skip_from_read {
            continue;
        }
        let Some(table) = extract_sql_table_after(line.trimmed, keyword, mode) else {
            continue;
        };
        let mut filter_columns = line.filters.clone();
        if keyword == "insert into " {
            filter_columns.extend(extract_insert_columns(line.window));
        }
        out.push(ResourceAccess {
            kind: ResourceKind::SqlTable,
            name: table,
            access: mode,
            path: line.path.to_string(),
            line: line.line_no,
            filter_columns,
        });
    }
}

fn sql_statement_window(lines: &[&str], index: usize) -> String {
    let mut window = String::new();
    for offset in 0..8 {
        let Some(line) = lines.get(index + offset) else {
            break;
        };
        let lower = line.to_ascii_lowercase();
        if offset > 0 && looks_like_sql_line(lower.trim()) {
            break;
        }
        window.push_str(&lower);
        window.push(' ');
        if let Some(semicolon) = window.find(';') {
            window.truncate(semicolon);
            break;
        }
        if quote_count_is_even(&window) {
            break;
        }
    }
    window
}

fn quote_count_is_even(line: &str) -> bool {
    let mut escaped = false;
    let mut single = 0usize;
    let mut double = 0usize;
    for ch in line.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' => single += 1,
            '"' => double += 1,
            _ => {}
        }
    }
    single % 2 == 0 && double % 2 == 0
}

fn extract_insert_columns(window_lower: &str) -> BTreeSet<String> {
    let mut columns = BTreeSet::new();
    let Some(pos) = window_lower.find("insert into ") else {
        return columns;
    };
    let rest = &window_lower[pos + "insert into ".len()..];
    let Some(open) = rest.find('(') else {
        return columns;
    };
    let Some(close) = rest[open + 1..].find(')') else {
        return columns;
    };
    for raw in rest[open + 1..open + 1 + close].split(',') {
        let column = raw.trim().trim_matches(['"', '`', '\'']);
        if !column.is_empty()
            && column.len() <= 64
            && column
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            columns.insert(column.to_string());
        }
    }
    columns
}

fn looks_like_sql_line(lower: &str) -> bool {
    let has_sql = lower.contains("insert into ")
        || lower.contains("delete from ")
        || (lower.contains("update ") && (lower.contains(" set ") || lower.ends_with(" set")))
        || (lower.contains("select ") && lower.contains(" from "))
        || (lower.contains("from ") && lower.contains(" where "))
        || (lower.contains("join ") && lower.contains(" on "));
    if !has_sql {
        return false;
    }
    // Avoid Python `from pkg import x` statements.
    !(lower.starts_with("from ") && lower.contains(" import "))
}

fn extract_sql_table_after(lower: &str, keyword: &str, mode: AccessMode) -> Option<String> {
    let pos = lower.find(keyword)?;
    if keyword == "update " && !lower[pos..].contains(" set") {
        return None;
    }
    if mode == AccessMode::Read && lower.starts_with("from ") && lower.contains(" import ") {
        return None;
    }
    let after = lower[pos + keyword.len()..].trim_start();
    let token = after
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '"' | '`')))
        .next()?
        .trim_matches(['"', '`']);
    let table = token.rsplit('.').next().unwrap_or(token);
    if table.len() < 2
        || table.len() > 48
        || SQL_STOP_TABLES.contains(&table)
        || !table.chars().next()?.is_ascii_alphabetic()
    {
        return None;
    }
    Some(table.to_string())
}

fn extract_where_columns(window_lower: &str) -> BTreeSet<String> {
    let mut columns = BTreeSet::new();
    let Some(where_pos) = window_lower.find(" where ") else {
        return columns;
    };
    let tail = &window_lower[where_pos + 7..];
    for column in TENANT_SCOPE_COLUMNS
        .iter()
        .chain(EXTRA_SCOPE_COLUMNS.iter())
    {
        if contains_word(tail, column) {
            columns.insert((*column).to_string());
        }
    }
    columns
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    for (idx, _) in haystack.match_indices(needle) {
        let before_ok = idx == 0
            || !haystack.as_bytes()[idx - 1].is_ascii_alphanumeric()
                && haystack.as_bytes()[idx - 1] != b'_';
        let after_idx = idx + needle.len();
        let after_ok = after_idx >= haystack.len()
            || !haystack.as_bytes()[after_idx].is_ascii_alphanumeric()
                && haystack.as_bytes()[after_idx] != b'_';
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

fn extract_state_file_resources(ctx: &FileContext<'_>, out: &mut Vec<ResourceAccess>) {
    for (index, line) in ctx.lines.iter().enumerate() {
        if let Some(access_mode) = classify_io_line(line) {
            push_state_file_hits(ctx.path, index + 1, line.trim(), access_mode, out);
        }
    }
}

fn classify_io_line(line: &str) -> Option<AccessMode> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with(['#', '/', '*', '@'])
        || trimmed.contains("router.get(")
        || trimmed.contains("app.get(")
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if WRITE_VERBS.iter().any(|verb| lower.contains(verb)) {
        return Some(AccessMode::Write);
    }
    IO_CONTEXT_VERBS
        .iter()
        .any(|verb| lower.contains(verb))
        .then_some(AccessMode::Read)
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

fn extract_env_resources(ctx: &FileContext<'_>, out: &mut Vec<ResourceAccess>) {
    for (index, line) in ctx.lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', '/', '*']) {
            continue;
        }
        if let Some((name, access)) = extract_env_var_on_line(trimmed) {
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

fn extract_env_var_on_line(line: &str) -> Option<(String, AccessMode)> {
    extract_call_env_var(line).or_else(|| extract_process_env_var(line))
}

fn extract_call_env_var(line: &str) -> Option<(String, AccessMode)> {
    for (marker, access) in [
        ("os.environ.get(", AccessMode::Read),
        ("os.getenv(", AccessMode::Read),
        ("std::env::var(", AccessMode::Read),
        ("env::var(", AccessMode::Read),
        ("os.Getenv(", AccessMode::Read),
        ("std::env::set_var(", AccessMode::Write),
        ("os.environ[", AccessMode::Read),
    ] {
        let Some(pos) = line.find(marker) else {
            continue;
        };
        let tail = &line[pos + marker.len()..];
        let name = quoted_literals(tail).into_iter().next()?;
        if !is_env_var_name(&name) {
            return None;
        }
        let actual = if marker == "os.environ[" && tail.contains("] =") {
            AccessMode::Write
        } else {
            access
        };
        return Some((name, actual));
    }
    None
}

fn extract_process_env_var(line: &str) -> Option<(String, AccessMode)> {
    let pos = line.find("process.env.")?;
    let tail = &line[pos + "process.env.".len()..];
    let name = tail
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .next()?;
    if !is_env_var_name(name) {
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

fn is_env_var_name(name: &str) -> bool {
    name.len() >= 3
        && name.len() <= 64
        && name
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
        && name.chars().any(|ch| ch.is_ascii_uppercase())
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

fn read_quoted_span(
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
