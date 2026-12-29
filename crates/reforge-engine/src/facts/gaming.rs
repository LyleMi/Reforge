use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::{LanguageCapability, LanguageFamily, comment_body, is_comment_node_kind};

use super::context::FileContext;

mod js_catch;
mod multi_lang;
mod rust_swallow;
mod waivers;
mod wrappers;

use multi_lang::is_substantive_comment;
pub(crate) use wrappers::extract_trivial_wrappers;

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
    let Some(parsed) = ctx.parsed else {
        return;
    };
    let Some(spec) = ctx.spec else {
        return;
    };
    if !spec.capabilities.contains(LanguageCapability::AntiGaming) {
        return;
    }

    waivers::extract_ast_waivers(ctx.path, parsed, spec, out);

    if parsed.family == LanguageFamily::Python {
        extract_python_line_golf(ctx, out);
        extract_python_silent_swallows(ctx.path, parsed, out);
        return;
    }

    multi_lang::extract_code_line_golf(ctx, parsed, out);

    match parsed.family {
        LanguageFamily::JavaScriptTypeScript => {
            js_catch::extract_js_silent_swallows(ctx.path, parsed, out);
        }
        LanguageFamily::Rust => {
            rust_swallow::extract_rust_silent_swallows(ctx.path, parsed, spec, out);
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

fn extract_python_line_golf(ctx: &FileContext<'_>, out: &mut Vec<GamingFinding>) {
    for (index, code_line) in ctx.code_lines.iter().enumerate() {
        let trimmed = code_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(msg) = detect_python_line_golf(trimmed) {
            push_gaming(out, GamingKind::LineGolf, ctx.path, index + 1, msg);
        }
    }
}

fn detect_python_line_golf(unquoted: &str) -> Option<String> {
    if (unquoted.starts_with("def ") || unquoted.starts_with("async def "))
        && let Some(close_paren) = matching_param_close_paren(unquoted)
        && let Some((_, body)) = unquoted[close_paren + 1..].split_once(':')
    {
        let body = body.trim();
        if !body.is_empty()
            && !matches!(body, "..." | "pass")
            && (body.contains(';') || body.len() > 48)
        {
            return Some(
                "single-line Python function packs executable logic on the declaration line"
                    .to_string(),
            );
        }
    }
    let statements = unquoted
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .count();
    if statements >= 2 {
        return Some(format!(
            "line packs {statements} semicolon-separated Python statements onto one line"
        ));
    }
    None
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

fn extract_python_silent_swallows(
    path: &str,
    parsed: &ParsedSourceFile,
    out: &mut Vec<GamingFinding>,
) {
    let source = parsed.file.source.as_ref();
    walk_python_excepts(parsed.tree.root_node(), source, path, out);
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
    if !is_broad_python_except_node(node, source) {
        return None;
    }
    let mut header_cursor = node.walk();
    for child in node.children(&mut header_cursor) {
        if is_comment_node_kind(child.kind())
            && let Ok(raw) = child.utf8_text(source.as_bytes())
            && is_substantive_comment(&comment_body(raw))
        {
            return None;
        }
    }
    let body = crate::lang::child_by_kind(node, "block")?;
    let mut statements = Vec::new();
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        if is_comment_node_kind(child.kind()) {
            if let Ok(raw) = child.utf8_text(source.as_bytes())
                && is_substantive_comment(&comment_body(raw))
            {
                return None;
            }
            continue;
        }
        if !child.is_named() {
            continue;
        }
        if subtree_has_substantive_comment(child, source) {
            return None;
        }
        if let Ok(text) = child.utf8_text(source.as_bytes()) {
            statements.push(text.trim());
        }
    }
    if statements.len() == 1
        && matches!(
            statements[0],
            "pass"
                | "..."
                | "return None"
                | "return True"
                | "return False"
                | "return []"
                | "return {}"
        )
    {
        return Some(format!(
            "broad exception handler silently swallows errors with `{}`",
            statements[0]
        ));
    }
    None
}

fn is_broad_python_except_node(node: Node<'_>, source: &str) -> bool {
    let mut cursor = node.walk();
    let mut non_block_children = Vec::new();
    for child in node.named_children(&mut cursor) {
        if child.kind() != "block" && !is_comment_node_kind(child.kind()) {
            non_block_children.push(child);
        }
    }
    if non_block_children.is_empty() {
        return true;
    }
    if non_block_children.len() == 1 {
        let expr = non_block_children[0];
        if let Ok(text) = expr.utf8_text(source.as_bytes()) {
            let trimmed = text.trim();
            return matches!(
                trimmed,
                "Exception" | "BaseException" | "(Exception,)" | "(BaseException,)"
            ) || trimmed.starts_with("Exception as ")
                || trimmed.starts_with("BaseException as ");
        }
    }
    false
}

fn subtree_has_substantive_comment(node: Node<'_>, source: &str) -> bool {
    if is_comment_node_kind(node.kind()) {
        return node
            .utf8_text(source.as_bytes())
            .ok()
            .is_some_and(|raw| is_substantive_comment(&comment_body(raw)));
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if subtree_has_substantive_comment(child, source) {
            return true;
        }
    }
    false
}
