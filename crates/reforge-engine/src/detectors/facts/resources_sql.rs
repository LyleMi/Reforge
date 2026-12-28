use std::collections::BTreeSet;

use crate::lang::LanguageFamily;

use super::context::{
    AccessMode, FileContext, ResourceAccess, ResourceKind, TENANT_SCOPE_COLUMNS,
    contains_bounded_token, read_quoted_span, strip_code_line_literals_and_comments_for_family,
};

const SQL_FROM: &str = "from ";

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
    "the",
    "this",
    "that",
    "your",
    "our",
];

const EXTRA_SCOPE_COLUMNS: &[&str] = &["owner_id", "user_id", "version"];

const SQL_EXEC_CONTEXT_MARKERS: &[&str] = &[
    "execute(",
    "executemany(",
    "executescript(",
    "query(",
    "queryrow(",
    "query_as",
    "query!(",
    "prepare(",
    "exec(",
    "fetchone",
    "fetchall",
    "cursor.",
    "cur.",
    "db.",
    "conn.",
    "tx.",
    "pool.",
    "sqlx",
    "sqlite",
    "postgres",
];

const SELECT_CLAUSE_MARKERS: &[&str] = &[
    " where ",
    " join ",
    " group by ",
    " order by ",
    " limit ",
    " having ",
    " union ",
    "%s",
    "$1",
    "=",
    ";",
];

const PREDICATE_MARKERS: &[&str] = &["=", "<>", "!=", " in (", " is ", " like ", "%s", "$1"];

struct SqlCandidate<'a> {
    path: &'a str,
    line_no: usize,
    raw: &'a str,
    lower: &'a str,
    has_exec_context: bool,
    filters: &'a BTreeSet<String>,
}

pub(super) fn extract_sql_resources(
    ctx: &FileContext<'_>,
    family: Option<LanguageFamily>,
    out: &mut Vec<ResourceAccess>,
) {
    let is_sql_file = ctx.path.ends_with(".sql");
    for (index, raw_line) in ctx.lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', '/', '*']) {
            continue;
        }
        let code_context =
            strip_code_line_literals_and_comments_for_family(trimmed, family).to_ascii_lowercase();
        let has_exec_context = is_sql_file
            || SQL_EXEC_CONTEXT_MARKERS
                .iter()
                .any(|marker| code_context.contains(marker));

        let candidates = if is_sql_file {
            vec![raw_line.to_string()]
        } else {
            extract_sql_string_candidates(&ctx.lines, index)
        };

        for candidate in candidates {
            let lower = candidate.to_ascii_lowercase();
            if !looks_like_sql_text(&candidate, &lower, has_exec_context) {
                continue;
            }
            let filters = extract_where_columns(&lower);
            push_sql_accesses(
                SqlCandidate {
                    path: ctx.path,
                    line_no: index + 1,
                    raw: &candidate,
                    lower: &lower,
                    has_exec_context,
                    filters: &filters,
                },
                out,
            );
        }
    }
}

fn extract_sql_string_candidates(lines: &[&str], index: usize) -> Vec<String> {
    let line = lines[index];
    let mut results = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let quote = bytes[i];
        if !matches!(quote, b'"' | b'\'' | b'`') {
            i += 1;
            continue;
        }
        if is_triple_start(bytes, i, quote) {
            let (content, closed_col) = collect_triple_string(lines, index, i + 3, quote);
            if !content.is_empty() {
                results.push(content);
            }
            match closed_col {
                Some(end_col) => i = end_col,
                None => break,
            }
            continue;
        }
        if let Some((literal, next_idx)) = read_quoted_span(line, bytes, i, quote) {
            if !literal.is_empty() {
                results.push(literal);
            }
            i = next_idx;
            continue;
        }
        if quote == b'`' {
            let content = collect_multiline_backtick(lines, index, i + 1);
            if !content.is_empty() {
                results.push(content);
            }
        }
        break;
    }

    if results.len() >= 2 && line_concatenates_strings(line) {
        let merged = results.join(" ");
        results.clear();
        results.push(merged);
    }

    results
}

fn is_triple_start(bytes: &[u8], i: usize, quote: u8) -> bool {
    quote != b'`' && i + 2 < bytes.len() && bytes[i + 1] == quote && bytes[i + 2] == quote
}

fn line_concatenates_strings(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut prev_end: Option<usize> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b'"' | b'\'' | b'`') {
            if let Some(end) = prev_end {
                let between = line[end..i].trim();
                if between.is_empty() || between == "+" {
                    return true;
                }
            }
            let Some((_, next)) = read_quoted_span(line, bytes, i, b) else {
                break;
            };
            prev_end = Some(next);
            i = next;
            continue;
        }
        i += 1;
    }
    false
}

fn collect_triple_string(
    lines: &[&str],
    start_line: usize,
    start_col: usize,
    quote: u8,
) -> (String, Option<usize>) {
    let delim = if quote == b'"' { "\"\"\"" } else { "'''" };
    let first_rest = &lines[start_line][start_col..];
    if let Some(end_offset) = first_rest.find(delim) {
        return (
            first_rest[..end_offset].to_string(),
            Some(start_col + end_offset + 3),
        );
    }
    let mut out = String::from(first_rest);
    for line in lines.iter().skip(start_line + 1).take(12) {
        out.push(' ');
        if let Some(end_offset) = line.find(delim) {
            out.push_str(&line[..end_offset]);
            break;
        }
        out.push_str(line);
    }
    (out, None)
}

fn collect_multiline_backtick(lines: &[&str], start_line: usize, start_col: usize) -> String {
    let mut out = String::from(&lines[start_line][start_col..]);
    for line in lines.iter().skip(start_line + 1).take(12) {
        out.push(' ');
        if let Some(end_offset) = line.find('`') {
            out.push_str(&line[..end_offset]);
            break;
        }
        out.push_str(line);
    }
    out
}

fn push_sql_accesses(candidate: SqlCandidate<'_>, out: &mut Vec<ResourceAccess>) {
    let mut emitted = BTreeSet::<(AccessMode, String)>::new();
    for (keyword, mode) in [
        ("insert into ", AccessMode::Write),
        ("update ", AccessMode::Write),
        ("delete from ", AccessMode::Write),
        (SQL_FROM, AccessMode::Read),
        ("join ", AccessMode::Read),
    ] {
        for table in extract_sql_tables_after(&candidate, keyword, mode) {
            if !emitted.insert((mode, table.clone())) {
                continue;
            }
            let mut filter_columns = candidate.filters.clone();
            if keyword == "insert into " {
                filter_columns.extend(extract_insert_columns(candidate.lower));
            }
            out.push(ResourceAccess {
                kind: ResourceKind::SqlTable,
                name: table,
                access: mode,
                path: candidate.path.to_string(),
                line: candidate.line_no,
                filter_columns,
            });
        }
    }
}

fn extract_insert_columns(window_lower: &str) -> BTreeSet<String> {
    let mut columns = BTreeSet::new();
    let Some(pos) = find_sql_keyword(window_lower, "insert into ") else {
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

fn looks_like_sql_text(raw: &str, lower: &str, has_exec_context: bool) -> bool {
    if lower.trim_start().starts_with(SQL_FROM) && lower.contains(" import ") {
        return false;
    }
    is_insert_sql(lower)
        || is_delete_sql(raw, lower, has_exec_context)
        || is_update_sql(lower)
        || select_looks_like_sql(raw, lower, has_exec_context)
        || is_clause_sql(lower, has_exec_context)
}

fn is_insert_sql(lower: &str) -> bool {
    has_sql_keyword(lower, "insert into ")
        && ["values", "select ", "default values", "("]
            .iter()
            .any(|marker| lower.contains(marker))
}

fn is_delete_sql(raw: &str, lower: &str, has_exec_context: bool) -> bool {
    has_sql_keyword(lower, "delete from ")
        && (has_exec_context
            || raw.contains("DELETE FROM ")
            || [" where ", " returning ", ";"]
                .iter()
                .any(|marker| lower.contains(marker)))
}

fn is_update_sql(lower: &str) -> bool {
    has_sql_keyword(lower, "update ") && update_has_set_assignment(lower)
}

fn is_clause_sql(lower: &str, has_exec_context: bool) -> bool {
    let has_pair = (has_sql_keyword(lower, SQL_FROM) && has_sql_keyword(lower, "where "))
        || (has_sql_keyword(lower, "join ") && has_sql_keyword(lower, "on "));
    has_pair && (has_exec_context || has_sql_predicate_operator(lower))
}

fn select_looks_like_sql(raw: &str, lower: &str, has_exec_context: bool) -> bool {
    let Some(select_pos) = find_sql_keyword(lower, "select ") else {
        return false;
    };
    let after_select = &lower[select_pos + "select ".len()..];
    let Some(from_rel) = find_sql_keyword(after_select, SQL_FROM) else {
        return false;
    };
    let projection = after_select[..from_rel].trim();
    if projection.is_empty() || contains_english_article(projection) {
        return false;
    }
    let has_sql_clause = SELECT_CLAUSE_MARKERS.iter().any(|m| lower.contains(m))
        || projection.contains(['*', '(', ',']);
    let has_uppercase_sql = raw.contains("SELECT ") && raw.contains("FROM ");
    has_exec_context || has_sql_clause || has_uppercase_sql
}

fn contains_english_article(projection: &str) -> bool {
    projection
        .split_whitespace()
        .any(|word| matches!(word, "a" | "an" | "the" | "your" | "my" | "this" | "that"))
}

fn update_has_set_assignment(lower: &str) -> bool {
    let Some(pos) = find_sql_keyword(lower, "update ") else {
        return false;
    };
    let rest = &lower[pos + "update ".len()..];
    let Some(set_pos) = find_sql_keyword(rest, "set ") else {
        return false;
    };
    rest[set_pos + "set ".len()..].contains('=')
}

fn has_sql_predicate_operator(lower: &str) -> bool {
    PREDICATE_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}

fn has_sql_keyword(lower: &str, keyword: &str) -> bool {
    find_sql_keyword(lower, keyword).is_some()
}

fn find_sql_keyword(lower: &str, keyword: &str) -> Option<usize> {
    find_all_sql_keywords(lower, keyword).into_iter().next()
}

fn find_all_sql_keywords(lower: &str, keyword: &str) -> Vec<usize> {
    let bytes = lower.as_bytes();
    lower
        .match_indices(keyword)
        .filter_map(|(idx, _)| {
            let before_ok =
                idx == 0 || !(bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_');
            before_ok.then_some(idx)
        })
        .collect()
}

fn extract_sql_tables_after(
    candidate: &SqlCandidate<'_>,
    keyword: &str,
    mode: AccessMode,
) -> Vec<String> {
    let lower = candidate.lower;
    if keyword == SQL_FROM
        && !candidate.has_exec_context
        && !candidate.raw.contains("FROM ")
        && !has_sql_predicate_operator(lower)
    {
        return Vec::new();
    }
    if mode == AccessMode::Read
        && lower.trim_start().starts_with(SQL_FROM)
        && lower.contains(" import ")
    {
        return Vec::new();
    }

    let mut tables = Vec::new();
    for pos in find_all_sql_keywords(lower, keyword) {
        if keyword == "update " && !update_has_set_assignment(&lower[pos..]) {
            continue;
        }
        // Do not emit a Read for the `FROM` that belongs to `DELETE FROM <table>`.
        if keyword == SQL_FROM && is_preceded_by_delete_keyword(lower, pos) {
            continue;
        }
        let after = lower[pos + keyword.len()..].trim_start();
        if keyword == SQL_FROM {
            collect_from_clause_tables(after, &mut tables);
        } else if let Some(table) = parse_table_token(after) {
            tables.push(table);
        }
    }
    tables
}

fn is_preceded_by_delete_keyword(lower: &str, from_pos: usize) -> bool {
    let before = lower[..from_pos].trim_end();
    before.ends_with("delete")
        && before
            .len()
            .checked_sub("delete".len() + 1)
            .and_then(|idx| before.as_bytes().get(idx))
            .is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
}

/// Extract one or more comma-separated table names after `FROM`, stopping at
/// SQL clauses (`WHERE`, `JOIN`, `GROUP`, `ORDER`, `LIMIT`, `SET`, `;`, `)`).
fn collect_from_clause_tables(after_from: &str, out: &mut Vec<String>) {
    let mut rest = after_from.trim_start();
    loop {
        if rest.is_empty() || rest.starts_with('(') {
            break;
        }
        let Some(table) = parse_table_token(rest) else {
            break;
        };
        out.push(table);
        let token_len = rest
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '"' | '`')))
            .unwrap_or(rest.len());
        rest = rest[token_len..].trim_start();
        // Skip optional alias (`AS alias` or bare `alias`) before checking for comma-joined tables.
        if let Some(after_as) = strip_sql_word(rest, "as") {
            let alias_len = after_as
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .unwrap_or(after_as.len());
            rest = after_as[alias_len..].trim_start();
        } else if let Some(next_word) = leading_ident(rest)
            && !SQL_STOP_TABLES.contains(&next_word)
        {
            rest = rest[next_word.len()..].trim_start();
        }
        let Some(after_comma) = rest.strip_prefix(',') else {
            break;
        };
        rest = after_comma.trim_start();
    }
}

fn strip_sql_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(word)?;
    rest.chars()
        .next()
        .is_some_and(char::is_whitespace)
        .then(|| rest.trim_start())
}

fn leading_ident(text: &str) -> Option<&str> {
    let end = text
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .unwrap_or(text.len());
    (end > 0).then_some(&text[..end])
}

fn parse_table_token(after: &str) -> Option<String> {
    let token = after
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '"' | '`')))
        .next()?
        .trim_matches(['"', '`']);
    let table = token.rsplit('.').next().unwrap_or(token);
    let valid = (2..=48).contains(&table.len())
        && !SQL_STOP_TABLES.contains(&table)
        && table
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic());
    valid.then(|| table.to_string())
}

fn extract_where_columns(window_lower: &str) -> BTreeSet<String> {
    let mut columns = BTreeSet::new();
    let Some(where_pos) = find_sql_keyword(window_lower, "where ") else {
        return columns;
    };
    let tail = &window_lower[where_pos + "where ".len()..];
    for column in TENANT_SCOPE_COLUMNS
        .iter()
        .chain(EXTRA_SCOPE_COLUMNS.iter())
    {
        if contains_bounded_token(tail, column, false) {
            columns.insert((*column).to_string());
        }
    }
    columns
}
