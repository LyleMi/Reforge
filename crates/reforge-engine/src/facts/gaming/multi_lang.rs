use std::collections::BTreeMap;

use tree_sitter::Node;

use crate::facts::context::FileContext;
use crate::lang::{LanguageFamily, LanguageSpec, callable_body_node};

use super::{GamingFinding, GamingKind, push_gaming};

const MAX_COMPACT_CODE_CHARS: usize = 200;
const MIN_DENSE_CONTROL_MARKERS: usize = 3;
const MIN_PACKED_JSX_LINE_CHARS: usize = 160;
const MIN_PACKED_JSX_TAGS: usize = 5;
const MIN_TWO_STMT_GOLF_CHARS: usize = 60;

#[derive(Default)]
pub(super) struct LineGolfAstFacts {
    jsx_counts: BTreeMap<usize, usize>,
    go_header_braces: BTreeMap<usize, (usize, usize)>,
    single_line_fn_bodies: BTreeMap<usize, Vec<(usize, usize)>>,
}

impl LineGolfAstFacts {
    pub(super) fn visit_node(
        &mut self,
        node: Node<'_>,
        spec: &'static LanguageSpec,
        is_jsx: bool,
        is_go: bool,
    ) {
        let kind = node.kind();
        if is_jsx && matches!(kind, "jsx_opening_element" | "jsx_self_closing_element") {
            *self
                .jsx_counts
                .entry(node.start_position().row)
                .or_insert(0) += 1;
        }
        if is_go {
            let row = node.start_position().row;
            let header = match kind {
                "if_statement" => node.child_by_field_name("consequence").map(|b| (b, 1)),
                "for_statement" => node.child_by_field_name("body").map(|b| (b, 2)),
                "expression_switch_statement" | "type_switch_statement" => {
                    let mut c = node.walk();
                    node.children(&mut c)
                        .find(|ch| !ch.is_named() && ch.kind() == "{")
                        .map(|b| (b, 1))
                }
                _ => None,
            }
            .filter(|(b, _)| b.start_position().row == row)
            .map(|(b, allowed_semis)| (b.start_position().column, allowed_semis));
            if let Some(header) = header {
                self.go_header_braces.entry(row).or_insert(header);
            }
        }
        let body = if matches!(kind, "arrow_function" | "function_expression") {
            node.child_by_field_name("body")
                .filter(|b| b.kind() == "statement_block")
        } else if kind != "generator_function"
            && (spec.callable_kinds.contains(&kind) || kind == "func_literal")
        {
            callable_body_node(node)
        } else {
            None
        };
        if let Some(b) = body
            && b.end_position().row == b.start_position().row
        {
            self.single_line_fn_bodies
                .entry(b.start_position().row)
                .or_default()
                .push((b.start_position().column, b.end_position().column));
        }
    }
}

pub(super) fn report_code_line_golf(
    ctx: &FileContext<'_>,
    family: LanguageFamily,
    facts: &LineGolfAstFacts,
    out: &mut Vec<GamingFinding>,
) {
    let is_go = family == LanguageFamily::Go;
    for (index, code_line) in ctx.code_lines.iter().enumerate() {
        let code_trimmed = code_line.trim();
        if code_trimmed.is_empty() {
            continue;
        }
        let raw_trimmed = ctx.lines.get(index).map_or("", |l| l.trim());
        let jsx_tags = facts.jsx_counts.get(&index).copied().unwrap_or(0);
        let go_brace = facts.go_header_braces.get(&index).copied();
        let fn_bodies = facts.single_line_fn_bodies.get(&index).map(Vec::as_slice);
        if let Some(msg) = detect_packed_statements(is_go, code_line, code_trimmed, go_brace)
            .or_else(|| detect_packed_single_line_fn(code_line, code_trimmed, fn_bodies))
            .or_else(|| detect_packed_jsx(raw_trimmed, jsx_tags))
            .or_else(|| detect_dense_wide_code(code_trimmed, family))
        {
            push_gaming(out, GamingKind::LineGolf, ctx.path, index + 1, msg);
        }
    }
}

fn detect_packed_jsx(raw_trimmed: &str, jsx_tags: usize) -> Option<String> {
    let char_len = raw_trimmed.chars().count();
    (char_len >= MIN_PACKED_JSX_LINE_CHARS
        && jsx_tags >= MIN_PACKED_JSX_TAGS
        && !is_type_decl_line(raw_trimmed))
    .then(|| {
        format!("compressed single-line JSX packs {jsx_tags} tags onto a {char_len}-character line")
    })
}

fn detect_dense_wide_code(code: &str, family: LanguageFamily) -> Option<String> {
    if is_type_decl_line(code) {
        return None;
    }
    let compact_len = non_ws_len(code);
    (compact_len >= MAX_COMPACT_CODE_CHARS
        && count_control_markers(code, family) >= MIN_DENSE_CONTROL_MARKERS)
    .then(|| format!("single code line packs {compact_len} non-string code characters with dense control flow"))
}

fn non_ws_len(code: &str) -> usize {
    code.chars().filter(|ch| !ch.is_whitespace()).count()
}

fn count_control_markers(code: &str, family: LanguageFamily) -> usize {
    let bytes = code.as_bytes();
    let mut total: usize = ["=>", "&&", "||", ";"]
        .iter()
        .map(|tok| code.matches(tok).count())
        .sum();
    for kw in ["return", "if", "else"] {
        total += code
            .match_indices(kw)
            .filter(|&(i, _)| {
                let before_ok = i == 0 || {
                    let b = bytes[i - 1];
                    !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
                };
                let after = i + kw.len();
                let after_ok = after >= bytes.len()
                    || !(bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_');
                before_ok && after_ok
            })
            .count();
    }
    if matches!(family, LanguageFamily::Rust | LanguageFamily::Go) {
        return total;
    }
    for (idx, &byte) in bytes.iter().enumerate() {
        if byte != b'?' {
            continue;
        }
        let next = bytes.get(idx + 1).copied();
        let prev = idx.checked_sub(1).and_then(|i| bytes.get(i).copied());
        if next == Some(b'?') || prev == Some(b'?') {
            continue;
        }
        let non_ternary = matches!(next, Some(b'.' | b':' | b';' | b',' | b')' | b']' | b'>'))
            && prev != Some(b' ');
        if !non_ternary {
            total += 1;
        }
    }
    total
}

fn detect_packed_statements(
    is_go: bool,
    raw_line: &str,
    code: &str,
    go_header: Option<(usize, usize)>,
) -> Option<String> {
    if is_type_decl_line(code) {
        return None;
    }
    let count = if is_go {
        count_go_statements(raw_line, code, go_header)
    } else {
        scan_top_level(code).1
    };
    (count >= 3 || (count == 2 && non_ws_len(code) >= MIN_TWO_STMT_GOLF_CHARS))
        .then(|| format!("line packs {count} semicolon-separated statements onto one line"))
}

fn count_go_statements(raw_line: &str, code: &str, go_header: Option<(usize, usize)>) -> usize {
    let Some((col, allowed_semis)) = go_header else {
        return scan_top_level(code).1;
    };
    if col >= raw_line.len() || !raw_line.is_char_boundary(col) || raw_line.as_bytes()[col] != b'{'
    {
        return 1;
    }
    if scan_top_level(&raw_line[..col]).0 > allowed_semis {
        return scan_top_level(code).1;
    }
    let inner = raw_line[col + 1..].trim();
    let inner = inner.strip_suffix('}').unwrap_or(inner).trim();
    if inner.is_empty() {
        1
    } else {
        scan_top_level(inner).1
    }
}

fn detect_packed_single_line_fn(
    raw_line: &str,
    code_trimmed: &str,
    bodies: Option<&[(usize, usize)]>,
) -> Option<String> {
    if non_ws_len(code_trimmed) < MIN_TWO_STMT_GOLF_CHARS {
        return None;
    }
    for &(start, end) in bodies? {
        if start < end
            && end <= raw_line.len()
            && raw_line.is_char_boundary(start)
            && raw_line.is_char_boundary(end)
        {
            let inner = raw_line[start..end]
                .trim()
                .strip_prefix('{')
                .and_then(|r| r.strip_suffix('}'))
                .map_or("", str::trim);
            let stmts = scan_top_level(inner).1;
            if stmts >= 2 {
                return Some(format!(
                    "single-line function packs {stmts} statements into one line"
                ));
            }
        }
    }
    None
}

fn is_type_decl_line(code: &str) -> bool {
    code.starts_with("type ")
        || code.starts_with("export type ")
        || code.starts_with("interface ")
        || code.starts_with("export interface ")
        || (code.starts_with('|') && !code.starts_with("||"))
}

/// Returns `(top_level_semicolons, top_level_statements)`.
fn scan_top_level(code: &str) -> (usize, usize) {
    let (mut paren, mut bracket, mut brace) = (0usize, 0usize, 0usize);
    let (mut semis, mut stmts, mut has_exec) = (0usize, 0usize, false);
    for ch in code.chars() {
        match ch {
            '(' => {
                paren += 1;
                has_exec = true;
            }
            ')' => paren = paren.saturating_sub(1),
            '[' => {
                bracket += 1;
                has_exec = true;
            }
            ']' => bracket = bracket.saturating_sub(1),
            '{' => brace += 1,
            '}' => brace = brace.saturating_sub(1),
            ';' if paren == 0 && bracket == 0 && brace == 0 => {
                semis += 1;
                if has_exec {
                    stmts += 1;
                    has_exec = false;
                }
            }
            _ if !ch.is_whitespace() && !matches!(ch, '{' | '}' | ')' | ']' | ',' | ';') => {
                has_exec = true;
            }
            _ => {}
        }
    }
    (semis, stmts + usize::from(has_exec))
}
