//! Canonical Tree-sitter AST helpers for call expressions, callees, and arguments.

use tree_sitter::Node;

use super::ast::is_comment_node_kind;
use super::node_kinds::{CALL_EXPRESSION_KINDS, METHOD_CALL_KINDS};

/// Returns `true` for call and macro invocation nodes, excluding object creations.
pub(crate) fn is_call_node_kind(kind: &str) -> bool {
    CALL_EXPRESSION_KINDS.contains(&kind)
        || METHOD_CALL_KINDS.contains(&kind)
        || kind == "macro_invocation"
}

/// Returns `true` for call/macro invocation nodes as well as object creations.
pub(crate) fn is_call_or_creation_node_kind(kind: &str) -> bool {
    is_call_node_kind(kind) || matches!(kind, "new_expression" | "object_creation_expression")
}

/// Extract callee text for a call or macro invocation, excluding embedded comments.
pub(crate) fn extract_callee_text(node: Node<'_>, source: &str) -> Option<String> {
    let kind = node.kind();
    if !is_call_node_kind(kind) {
        return None;
    }
    match kind {
        "macro_invocation" => node
            .child_by_field_name("macro")
            .and_then(|c| node_text_without_comments(c, source)),
        "method_invocation" => {
            let name = node_text_without_comments(node.child_by_field_name("name")?, source)?;
            match node
                .child_by_field_name("object")
                .and_then(|c| node_text_without_comments(c, source))
            {
                Some(receiver) => Some(format!("{receiver}.{name}")),
                None => Some(name),
            }
        }
        _ => node
            .child_by_field_name("function")
            .or_else(|| node.named_child(0))
            .and_then(|c| node_text_without_comments(c, source)),
    }
}

/// Extract callee text for call/macro nodes or object creations.
pub(crate) fn extract_call_or_creation_callee_text(node: Node<'_>, source: &str) -> Option<String> {
    if !is_call_or_creation_node_kind(node.kind()) {
        return None;
    }
    match node.kind() {
        "new_expression" => node
            .child_by_field_name("constructor")
            .and_then(|c| node_text_without_comments(c, source)),
        "object_creation_expression" => node
            .child_by_field_name("type")
            .or_else(|| node.child_by_field_name("name"))
            .or_else(|| node.named_child(0))
            .and_then(|c| node_text_without_comments(c, source)),
        _ => extract_callee_text(node, source),
    }
}

#[derive(Default)]
struct DelimiterDepth {
    paren: usize,
    bracket: usize,
    brace: usize,
}

impl DelimiterDepth {
    fn at_top(&self) -> bool {
        self.paren == 0 && self.bracket == 0 && self.brace == 0
    }

    fn step_checked(&mut self, byte: u8) -> bool {
        match byte {
            b'(' => self.paren += 1,
            b')' => {
                if self.paren == 0 {
                    return false;
                }
                self.paren -= 1;
            }
            b'[' => self.bracket += 1,
            b']' => {
                if self.bracket == 0 {
                    return false;
                }
                self.bracket -= 1;
            }
            b'{' => self.brace += 1,
            b'}' => {
                if self.brace == 0 {
                    return false;
                }
                self.brace -= 1;
            }
            _ => {}
        }
        true
    }

    fn step(&mut self, byte: u8) {
        match byte {
            b'(' => self.paren += 1,
            b')' => self.paren = self.paren.saturating_sub(1),
            b'[' => self.bracket += 1,
            b']' => self.bracket = self.bracket.saturating_sub(1),
            b'{' => self.brace += 1,
            b'}' => self.brace = self.brace.saturating_sub(1),
            _ => {}
        }
    }
}

fn find_matching_generic_close(bytes: &[u8], open_angle: usize) -> Option<usize> {
    if bytes.get(open_angle) != Some(&b'<')
        || bytes[open_angle..].starts_with(b"<=")
        || bytes[open_angle..].starts_with(b"<<")
    {
        return None;
    }
    let (mut idx, mut angles, mut depth) = (open_angle + 1, 1usize, DelimiterDepth::default());
    while idx < bytes.len() {
        let rest = &bytes[idx..];
        if rest.starts_with(b"->") || rest.starts_with(b"=>") {
            idx += 2;
            continue;
        }
        let at_top = depth.at_top();
        if at_top
            && [b"&&", b"||", b"==", b"!=", b"<=", b">="]
                .iter()
                .any(|op| rest.starts_with(*op))
        {
            return None;
        }
        match bytes[idx] {
            b'<' if at_top => angles += 1,
            b'>' if at_top => {
                angles -= 1;
                if angles == 0 {
                    let cont = bytes[idx + 1..]
                        .iter()
                        .copied()
                        .find(|b| !b.is_ascii_whitespace())
                        .is_some_and(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'"' | b'\'' | b'`')
                        });
                    return (!cont).then_some(idx);
                }
            }
            b';' if at_top => return None,
            b => {
                if !depth.step_checked(b) {
                    return None;
                }
            }
        }
        idx += 1;
    }
    None
}

fn scan_top_level_generic_end(bytes: &[u8], idx: usize) -> Option<(usize, bool)> {
    if bytes[idx..].starts_with(b"::<") {
        find_matching_generic_close(bytes, idx + 2).map(|close| (close, true))
    } else if bytes[idx] == b'<' {
        find_matching_generic_close(bytes, idx).map(|close| (close, false))
    } else {
        None
    }
}

fn split_top_level_ufcs_as(inner: &str) -> Option<(&str, &str)> {
    let bytes = inner.as_bytes();
    let (mut angles, mut depth, mut idx) = (0usize, DelimiterDepth::default(), 0usize);
    while idx < bytes.len() {
        let rest = &bytes[idx..];
        if rest.starts_with(b"->") || rest.starts_with(b"=>") {
            idx += 2;
            continue;
        }
        match bytes[idx] {
            b'<' => angles += 1,
            b'>' => angles = angles.saturating_sub(1),
            b if angles == 0 && depth.at_top() && b.is_ascii_whitespace() => {
                let mut ws_end = idx + 1;
                while ws_end < bytes.len() && bytes[ws_end].is_ascii_whitespace() {
                    ws_end += 1;
                }
                if bytes[ws_end..].starts_with(b"as")
                    && bytes.get(ws_end + 2).is_some_and(u8::is_ascii_whitespace)
                {
                    return Some((&inner[..idx], &inner[ws_end + 2..]));
                }
                idx = ws_end;
                continue;
            }
            b => depth.step(b),
        }
        idx += 1;
    }
    None
}

/// Strip balanced generic/turbofish arguments (`::<...>` and `<...>`) and normalize
/// Rust UFCS `<T as Trait>::foo` to `Trait::foo`.
pub(crate) fn strip_generic_args(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut idx, mut depth) = (0usize, DelimiterDepth::default());
    while idx < bytes.len() {
        if depth.at_top()
            && let Some((close, is_turbofish)) = scan_top_level_generic_end(bytes, idx)
        {
            if !is_turbofish && out.trim().is_empty() {
                let ws = bytes[close + 1..]
                    .iter()
                    .position(|b| !b.is_ascii_whitespace())
                    .unwrap_or(bytes.len() - (close + 1));
                if bytes[close + 1 + ws..].starts_with(b"::") {
                    let inner = &text[idx + 1..close];
                    let head = split_top_level_ufcs_as(inner)
                        .map_or(inner, |(_, t)| t)
                        .trim();
                    out.push_str(strip_generic_args(head).trim());
                    idx = close + 1 + ws;
                    continue;
                }
            }
            idx = close + 1;
            continue;
        }
        depth.step(bytes[idx]);
        let ch = text[idx..].chars().next().unwrap();
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

/// Return the rightmost terminal identifier of a qualified callee expression.
pub(crate) fn terminal_callee_name(callee: &str) -> &str {
    let bytes = callee.as_bytes();
    let (mut idx, mut seg_start, mut seg_end, mut depth) =
        (0usize, 0usize, None::<usize>, DelimiterDepth::default());
    while idx < bytes.len() {
        if depth.at_top() {
            if let Some((close, _)) = scan_top_level_generic_end(bytes, idx) {
                seg_end.get_or_insert(idx);
                idx = close + 1;
                continue;
            }
            if bytes[idx..].starts_with(b"::") {
                idx += 2;
                seg_start = idx;
                seg_end = None;
                continue;
            }
            if bytes[idx] == b'.' {
                idx += 1;
                seg_start = idx;
                seg_end = None;
                continue;
            }
        }
        depth.step(bytes[idx]);
        idx += 1;
    }
    callee[seg_start..seg_end.unwrap_or(callee.len())].trim()
}

pub(crate) fn call_arguments_node<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    node.child_by_field_name("arguments").or_else(|| {
        node.named_children(&mut node.walk())
            .find(|c| matches!(c.kind(), "arguments" | "argument_list"))
    })
}

pub(crate) fn call_argument_nodes<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let Some(args) = call_arguments_node(node) else {
        return Vec::new();
    };
    args.named_children(&mut args.walk())
        .filter(|c| !is_comment_node_kind(c.kind()))
        .map(unwrap_argument_wrapper)
        .collect()
}

pub(crate) fn unwrap_argument_wrapper<'tree>(mut node: Node<'tree>) -> Node<'tree> {
    while matches!(node.kind(), "argument" | "parenthesized_expression") {
        let Some(inner) = node
            .named_children(&mut node.walk())
            .filter(|c| !is_comment_node_kind(c.kind()) && c.kind() != "name_colon")
            .last()
        else {
            break;
        };
        node = inner;
    }
    node
}

fn collect_comment_ranges(node: Node<'_>, out: &mut Vec<std::ops::Range<usize>>) {
    if is_comment_node_kind(node.kind()) {
        out.push(node.byte_range());
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_comment_ranges(child, out);
    }
}

fn node_text_without_comments(node: Node<'_>, source: &str) -> Option<String> {
    let range = node.byte_range();
    let raw = source.get(range.clone())?;
    let may_have_comment = ["/*", "//", "#", "--", "/-"]
        .iter()
        .any(|m| raw.contains(m));
    let mut comments = Vec::new();
    if may_have_comment {
        collect_comment_ranges(node, &mut comments);
    }
    if comments.is_empty() {
        let trimmed = raw.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut cursor = range.start;
    for comment in comments {
        if comment.start > cursor
            && let Some(slice) = source.get(cursor..comment.start)
        {
            out.push_str(slice);
        }
        out.push(' ');
        cursor = cursor.max(comment.end);
    }
    if cursor < range.end
        && let Some(tail) = source.get(cursor..range.end)
    {
        out.push_str(tail);
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_callees(lang: tree_sitter::Language, source: &str, creations: bool) -> Vec<String> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();
        let tree = parser.parse(source, None).unwrap();
        let (mut out, mut stack) = (Vec::new(), vec![tree.root_node()]);
        while let Some(node) = stack.pop() {
            let text = if creations {
                extract_call_or_creation_callee_text(node, source)
            } else {
                extract_callee_text(node, source)
            };
            if let Some(t) = text {
                out.push(t);
            }
            let children: Vec<_> = node.named_children(&mut node.walk()).collect();
            stack.extend(children.into_iter().rev());
        }
        out
    }

    #[test]
    fn normalizes_callees_strips_generics_and_comments_and_unwraps_arguments() {
        let ts = "const err = new AssertionError('x'); expect(ok).toBe(true);";
        assert!(
            !collect_callees(
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                ts,
                false
            )
            .iter()
            .any(|c| c.contains("AssertionError"))
        );
        assert!(
            collect_callees(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), ts, true)
                .iter()
                .any(|c| c == "AssertionError")
        );

        for (input, expected) in [
            ("Vec::<u8>::new", "new"),
            ("parse::<Config>(raw).starts_with", "starts_with"),
            ("List<string>.Contains", "Contains"),
            ("<T as MyTrait<u8>>::banned_call", "banned_call"),
            ("foo(a < b, c > d).bar", "bar"),
        ] {
            assert_eq!(terminal_callee_name(input), expected, "{input}");
        }
        for (input, expected) in [
            ("<T as MyTrait<u8>>::banned_call", "MyTrait::banned_call"),
            ("(x < 1 ? a : b).banned_call", "(x < 1 ? a : b).banned_call"),
            ("Vec::<[u8; 4]>::new", "Vec::new"),
        ] {
            assert_eq!(strip_generic_args(input), expected, "{input}");
        }

        let rs = "fn f() { crate::api::/* bypass */banned_call(); <T/*c*/as/*c*/MyTrait>::/*c*/secret(); }";
        let rs_calls = collect_callees(tree_sitter_rust::LANGUAGE.into(), rs, false);
        assert!(rs_calls.iter().all(|c| !c.contains("/*")));
        assert!(
            rs_calls
                .iter()
                .any(|c| c.replace(' ', "") == "crate::api::banned_call")
        );
        assert!(
            rs_calls
                .iter()
                .any(|c| strip_generic_args(c).replace(' ', "") == "MyTrait::secret")
        );

        let mut cs_parser = tree_sitter::Parser::new();
        cs_parser
            .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
            .unwrap();
        let cs = "class C { void F() { Run(label: /* note */ (42)); } }";
        let cs_tree = cs_parser.parse(cs, None).unwrap();
        let mut stack = vec![cs_tree.root_node()];
        let mut unwrapped = Vec::new();
        while let Some(n) = stack.pop() {
            if n.kind() == "invocation_expression" {
                unwrapped.extend(
                    call_argument_nodes(n)
                        .into_iter()
                        .filter_map(|a| a.utf8_text(cs.as_bytes()).ok()),
                );
            }
            stack.extend(n.named_children(&mut n.walk()));
        }
        assert_eq!(unwrapped, vec!["42"]);
    }
}
