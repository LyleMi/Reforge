use std::collections::BTreeSet;

use tree_sitter::Node;

use crate::lang::{
    LanguageCapability, LanguageFamily, child_by_kind, comment_body, is_comment_node_kind,
    unwrap_argument_wrapper,
};

use super::context::{FileCommentMap, FileContext, collect_file_comments};

mod js_catch;
mod multi_lang;
mod rust_swallow;
mod waivers;
mod wrappers;

pub(crate) use wrappers::extract_trivial_wrappers;

pub(super) const VACUOUS_EXCUSE_WORDS: &[&str] = &[
    "fix", "ignore", "ignored", "ok", "okay", "tmp", "temp", "todo", "hack", "lint", "wip", "noop",
    "pass", "suppress", "silence", "bypass", "disabled", "skip",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum GamingKind {
    LineGolf,
    UnreasonedWaiver,
    SilentSwallow,
    TrivialWrapper,
    FragmentedSplit,
}

impl GamingKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::LineGolf => "line_golf",
            Self::UnreasonedWaiver => "unreasoned_waiver",
            Self::SilentSwallow => "silent_swallow",
            Self::TrivialWrapper => "trivial_wrapper",
            Self::FragmentedSplit => "fragmented_split",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct GamingFinding {
    pub(crate) kind: GamingKind,
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) symbol: Option<String>,
    pub(crate) message: String,
}

pub(crate) fn extract_file_gaming(ctx: &FileContext<'_>, out: &mut Vec<GamingFinding>) {
    let (Some(parsed), Some(spec)) = (ctx.parsed, ctx.spec) else {
        return;
    };
    if !spec.capabilities.contains(LanguageCapability::AntiGaming) {
        return;
    }

    let comments = matches!(
        parsed.family,
        LanguageFamily::Rust | LanguageFamily::Java | LanguageFamily::CSharp
    )
    .then(|| collect_file_comments(parsed, spec));

    waivers::extract_ast_waivers(ctx.path, parsed, spec, comments.as_ref(), out);

    if parsed.family == LanguageFamily::Python {
        extract_python_line_golf(ctx, out);
        walk_python_excepts(
            parsed.tree.root_node(),
            parsed.file.source.as_ref(),
            ctx.path,
            out,
        );
        return;
    }

    multi_lang::extract_code_line_golf(ctx, parsed, out);
    match parsed.family {
        LanguageFamily::JavaScriptTypeScript | LanguageFamily::Java | LanguageFamily::CSharp => {
            js_catch::extract_js_silent_swallows(ctx.path, parsed, out);
        }
        LanguageFamily::Rust => {
            if let Some(comments) = comments.as_ref() {
                rust_swallow::extract_rust_silent_swallows(ctx.path, parsed, spec, comments, out);
            }
        }
        _ => {}
    }
}

pub(super) fn push_gaming(
    out: &mut Vec<GamingFinding>,
    kind: GamingKind,
    path: &str,
    line: usize,
    message: String,
) {
    out.push(GamingFinding {
        kind,
        path: path.to_string(),
        line,
        symbol: None,
        message,
    });
}

pub(super) fn is_vacuous_word(word: &str) -> bool {
    VACUOUS_EXCUSE_WORDS
        .iter()
        .any(|w| word.eq_ignore_ascii_case(w))
}

pub(super) fn is_substantive_word(word: &str) -> bool {
    word.chars().count() >= 2 && word.chars().any(char::is_alphabetic) && !is_vacuous_word(word)
}

pub(super) fn is_substantive_comment(comment_text: &str) -> bool {
    let cleaned = comment_text.trim_matches(|ch: char| {
        ch.is_whitespace() || matches!(ch, '#' | '/' | '*' | '-' | ':' | ';' | '!' | '.')
    });
    cleaned
        .chars()
        .filter(|ch| !ch.is_ascii() && ch.is_alphanumeric())
        .count()
        >= 4
        || cleaned
            .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
            .any(is_substantive_word)
}

pub(super) fn has_nearby_comment(
    start_line: usize,
    end_line: usize,
    comments: &FileCommentMap,
    skip_lines: Option<&BTreeSet<usize>>,
    predicate: impl Fn(&str) -> bool,
) -> bool {
    (start_line..=end_line).any(|line| {
        comments
            .line_comments
            .get(&line)
            .is_some_and(|items| items.iter().any(|c| predicate(c)))
    }) || has_preceding_comment(start_line, comments, skip_lines, predicate)
}

pub(super) fn has_preceding_comment(
    start_line: usize,
    comments: &FileCommentMap,
    skip_lines: Option<&BTreeSet<usize>>,
    predicate: impl Fn(&str) -> bool,
) -> bool {
    let (mut cursor, mut saw_comment) = (start_line, false);
    while cursor > 1 {
        cursor -= 1;
        if comments.comment_only_lines.contains(&cursor)
            && let Some(items) = comments.line_comments.get(&cursor)
        {
            saw_comment = true;
            if items.iter().any(|c| predicate(c)) {
                return true;
            }
            continue;
        }
        if !saw_comment && skip_lines.is_some_and(|s| s.contains(&cursor)) {
            continue;
        }
        break;
    }
    false
}

fn matching_param_close_paren(header: &str) -> Option<usize> {
    let open = header.find('(')?;
    let mut depth = 0usize;
    for (offset, ch) in header[open..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_python_line_golf(ctx: &FileContext<'_>, out: &mut Vec<GamingFinding>) {
    for (index, code_line) in ctx.code_lines.iter().enumerate() {
        let trimmed = code_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg = if (trimmed.starts_with("def ") || trimmed.starts_with("async def "))
            && let Some(close) = matching_param_close_paren(trimmed)
            && let Some((_, body)) = trimmed[close + 1..].split_once(':')
            && let body = body.trim()
            && !body.is_empty()
            && !matches!(body, "..." | "pass")
            && (body.contains(';') || body.len() > 48)
        {
            Some(
                "single-line Python function packs executable logic on the declaration line".into(),
            )
        } else {
            let stmts = trimmed
                .split(';')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .count();
            (stmts >= 2).then(|| {
                format!("line packs {stmts} semicolon-separated Python statements onto one line")
            })
        };
        if let Some(msg) = msg {
            push_gaming(out, GamingKind::LineGolf, ctx.path, index + 1, msg);
        }
    }
}

fn walk_python_excepts(node: Node<'_>, source: &str, path: &str, out: &mut Vec<GamingFinding>) {
    if node.kind() == "except_clause"
        && let Some(msg) = check_python_except_node(node, source)
    {
        push_gaming(
            out,
            GamingKind::SilentSwallow,
            path,
            node.start_position().row + 1,
            msg,
        );
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_python_excepts(child, source, path, out);
    }
}

fn check_python_except_node(node: Node<'_>, source: &str) -> Option<String> {
    if !is_broad_python_except(node, source) {
        return None;
    }
    let body = child_by_kind(node, "block")?;
    let mut c = body.walk();
    let stmts: Vec<_> = body
        .named_children(&mut c)
        .filter(|ch| !is_comment_node_kind(ch.kind()))
        .collect();
    if stmts.len() == 1
        && let Some(label) = python_swallow_label(stmts[0], source)
        && !subtree_has_substantive_comment(node, source)
    {
        return Some(format!(
            "broad exception handler silently swallows errors with `{label}`"
        ));
    }
    None
}

fn python_swallow_label(stmt: Node<'_>, source: &str) -> Option<String> {
    match stmt.kind() {
        "pass_statement" => Some("pass".into()),
        "expression_statement" => {
            let mut c = stmt.walk();
            let mut exprs = stmt
                .named_children(&mut c)
                .filter(|ch| !is_comment_node_kind(ch.kind()));
            let expr = unwrap_argument_wrapper(exprs.next()?);
            (exprs.next().is_none() && expr.kind() == "ellipsis").then(|| "...".into())
        }
        "return_statement" => {
            let mut c = stmt.walk();
            let vals: Vec<_> = stmt
                .named_children(&mut c)
                .filter(|ch| !is_comment_node_kind(ch.kind()))
                .collect();
            if vals.is_empty() {
                return Some("return".into());
            }
            let val = (vals.len() == 1).then(|| unwrap_argument_wrapper(vals[0]))?;
            let empty_coll = matches!(val.kind(), "list" | "dictionary") && {
                let mut vc = val.walk();
                val.named_children(&mut vc)
                    .all(|ch| is_comment_node_kind(ch.kind()))
            };
            (matches!(val.kind(), "none" | "true" | "false") || empty_coll).then(|| {
                stmt.utf8_text(source.as_bytes())
                    .ok()
                    .map_or("return", str::trim)
                    .to_string()
            })
        }
        _ => None,
    }
}

fn is_broad_python_except(node: Node<'_>, source: &str) -> bool {
    let alias_id = node.child_by_field_name("alias").map(|a| a.id());
    let mut c = node.walk();
    let values: Vec<_> = node
        .named_children(&mut c)
        .filter(|ch| {
            ch.kind() != "block" && !is_comment_node_kind(ch.kind()) && Some(ch.id()) != alias_id
        })
        .collect();
    values.is_empty()
        || values
            .into_iter()
            .any(|expr| python_except_expr_is_broad(expr, source))
}

fn python_except_expr_is_broad(expr: Node<'_>, source: &str) -> bool {
    let inner = unwrap_argument_wrapper(expr);
    match inner.kind() {
        "identifier" => matches!(
            inner.utf8_text(source.as_bytes()).ok().map(str::trim),
            Some("Exception" | "BaseException")
        ),
        "as_pattern" => {
            let mut c = inner.walk();
            inner
                .named_children(&mut c)
                .find(|ch| !is_comment_node_kind(ch.kind()))
                .is_some_and(|t| python_except_expr_is_broad(t, source))
        }
        "tuple" | "expression_list" => {
            let mut c = inner.walk();
            inner
                .named_children(&mut c)
                .filter(|ch| !is_comment_node_kind(ch.kind()))
                .any(|item| python_except_expr_is_broad(item, source))
        }
        _ => false,
    }
}

pub(super) fn subtree_has_substantive_comment(node: Node<'_>, source: &str) -> bool {
    if is_comment_node_kind(node.kind()) {
        return node
            .utf8_text(source.as_bytes())
            .ok()
            .is_some_and(|raw| is_substantive_comment(&comment_body(raw)));
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|child| subtree_has_substantive_comment(child, source))
}
