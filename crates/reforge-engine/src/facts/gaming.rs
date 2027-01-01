use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::lang::{
    FUNCTION_DEFINITION, LanguageCapability, LanguageFamily, child_by_kind, comment_body,
    first_non_comment_named_child, is_comment_node_kind, node_text, node_trimmed_text,
    non_comment_named_children, unwrap_argument_wrapper, walk_named_tree,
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

    let source = parsed.file.source.as_ref();
    let family = parsed.family;
    let comments = matches!(
        family,
        LanguageFamily::Rust | LanguageFamily::Java | LanguageFamily::CSharp
    )
    .then(|| collect_file_comments(parsed, &ctx.inline_test_byte_ranges));

    if matches!(
        family,
        LanguageFamily::Python | LanguageFamily::Go | LanguageFamily::JavaScriptTypeScript
    ) {
        waivers::extract_comment_waivers(ctx.path, parsed, source, out);
    }

    let mut waiver_visitor = comments.as_ref().map(|comments| {
        waivers::AstWaiverVisitor::new(
            ctx.path,
            source,
            family,
            comments,
            &ctx.inline_test_byte_ranges,
        )
    });
    let is_go = family == LanguageFamily::Go;
    let is_jsx = std::path::Path::new(ctx.path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tsx") || e.eq_ignore_ascii_case("jsx"));
    let mut line_golf_facts = multi_lang::LineGolfAstFacts::default();
    let mut python_single_line_bodies = BTreeMap::<usize, (usize, Option<usize>)>::new();
    let mut rust_drop_end_byte = 0usize;

    walk_named_tree(parsed.tree.root_node(), |node| {
        if spec.is_inline_test_item(node, source) || is_comment_node_kind(node.kind()) {
            return false;
        }
        if family == LanguageFamily::Rust && rust_swallow::is_rust_drop_method(node, source) {
            rust_drop_end_byte = rust_drop_end_byte.max(node.end_byte());
        }
        if let Some(visitor) = &mut waiver_visitor {
            visitor.visit_node(node, out);
        }
        if family == LanguageFamily::Python {
            match node.kind() {
                "except_clause" => {
                    if let Some(msg) = check_python_except_node(node, source) {
                        push_gaming(
                            out,
                            GamingKind::SilentSwallow,
                            ctx.path,
                            node.start_position().row + 1,
                            msg,
                        );
                    }
                }
                FUNCTION_DEFINITION => {
                    let row = node.start_position().row;
                    if let Some(body) = node.child_by_field_name("body")
                        && body.start_position().row == row
                    {
                        let end_col = if body.end_position().row == row {
                            Some(body.end_position().column)
                        } else if body.end_position().row == row + 1
                            && body.end_position().column == 0
                        {
                            None
                        } else {
                            return true;
                        };
                        python_single_line_bodies
                            .entry(row)
                            .or_insert((body.start_position().column, end_col));
                    }
                }
                _ => {}
            }
            return true;
        }
        line_golf_facts.visit_node(node, spec, is_jsx, is_go);
        match family {
            LanguageFamily::JavaScriptTypeScript
            | LanguageFamily::Java
            | LanguageFamily::CSharp => {
                js_catch::visit_catch_node(node, source, ctx.path, family, out);
            }
            LanguageFamily::Rust if node.start_byte() >= rust_drop_end_byte => {
                if let Some(comments) = comments.as_ref() {
                    rust_swallow::visit_rust_swallow_node(node, source, ctx.path, comments, out);
                }
            }
            _ => {}
        }
        true
    });

    if family == LanguageFamily::Python {
        extract_python_line_golf(ctx, &python_single_line_bodies, out);
    } else {
        multi_lang::report_code_line_golf(ctx, family, &line_golf_facts, out);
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

pub(super) fn has_substantive_text(
    cleaned: &str,
    min_non_ascii: usize,
    min_words: usize,
    allow_hyphen_in_word: bool,
) -> bool {
    !cleaned.is_empty()
        && (cleaned
            .chars()
            .filter(|ch| !ch.is_ascii() && ch.is_alphanumeric())
            .count()
            >= min_non_ascii
            || cleaned
                .split(|ch: char| {
                    !(ch.is_alphanumeric() || ch == '_' || (allow_hyphen_in_word && ch == '-'))
                })
                .filter(|word| is_substantive_word(word))
                .count()
                >= min_words)
}

pub(super) fn is_substantive_comment(comment_text: &str) -> bool {
    let cleaned = comment_text.trim_matches(|ch: char| {
        ch.is_whitespace() || matches!(ch, '#' | '/' | '*' | '-' | ':' | ';' | '!' | '.')
    });
    has_substantive_text(cleaned, 4, 1, false)
}

pub(super) fn is_substantive_comment_node(node: Node<'_>, source: &str) -> bool {
    is_comment_node_kind(node.kind())
        && node_text(node, source).is_some_and(|raw| is_substantive_comment(&comment_body(raw)))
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

fn extract_python_line_golf(
    ctx: &FileContext<'_>,
    single_line_bodies: &BTreeMap<usize, (usize, Option<usize>)>,
    out: &mut Vec<GamingFinding>,
) {
    for (index, code_line) in ctx.code_lines.iter().enumerate() {
        let trimmed = code_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let body_slice = single_line_bodies.get(&index).and_then(|&(start, end)| {
            let end = end.unwrap_or(code_line.len()).min(code_line.len());
            (start < end && code_line.is_char_boundary(start) && code_line.is_char_boundary(end))
                .then(|| code_line[start..end].trim())
        });
        let msg = if let Some(body) = body_slice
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

fn check_python_except_node(node: Node<'_>, source: &str) -> Option<String> {
    if !is_broad_python_except(node, source) {
        return None;
    }
    let body = child_by_kind(node, "block")?;
    let stmts = non_comment_named_children(body);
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
            let exprs = non_comment_named_children(stmt);
            (exprs.len() == 1 && unwrap_argument_wrapper(exprs[0]).kind() == "ellipsis")
                .then(|| "...".into())
        }
        "return_statement" => {
            let vals = non_comment_named_children(stmt);
            if vals.is_empty() {
                return Some("return".into());
            }
            let val = (vals.len() == 1).then(|| unwrap_argument_wrapper(vals[0]))?;
            let empty_coll = matches!(val.kind(), "list" | "dictionary")
                && first_non_comment_named_child(val).is_none();
            (matches!(val.kind(), "none" | "true" | "false") || empty_coll).then(|| {
                node_trimmed_text(stmt, source)
                    .unwrap_or("return")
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
            node_trimmed_text(inner, source),
            Some("Exception" | "BaseException")
        ),
        "as_pattern" => first_non_comment_named_child(inner)
            .is_some_and(|t| python_except_expr_is_broad(t, source)),
        "tuple" | "expression_list" => non_comment_named_children(inner)
            .into_iter()
            .any(|item| python_except_expr_is_broad(item, source)),
        _ => false,
    }
}

pub(super) fn subtree_has_substantive_comment(node: Node<'_>, source: &str) -> bool {
    if is_comment_node_kind(node.kind()) {
        return is_substantive_comment_node(node, source);
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|child| subtree_has_substantive_comment(child, source))
}
