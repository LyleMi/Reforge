//! Multi-language Tree-sitter assertion extraction and vacuous-assertion classification.

use tree_sitter::{Node, Tree};

use super::ast::{IDENTIFIER_KIND, child_by_kind, is_comment_node_kind};
use super::calls::{
    call_argument_nodes, extract_callee_text, is_call_node_kind, unwrap_argument_wrapper,
};
use super::literals::decode_ast_string_literal;
use super::node_kinds::{is_number_literal_kind, is_string_literal_kind};
use super::specs::LanguageSpec;

const TRUE_ASSERT_CALLEES: &[&str] = &[
    "asserttrue",
    "assert_true",
    "assert.true",
    "assert.istrue",
    "require.true",
];

const FALSE_ASSERT_CALLEES: &[&str] = &[
    "assertfalse",
    "assert_false",
    "assert.false",
    "assert.isfalse",
    "require.false",
];

const EQUAL_ASSERT_CALLEES: &[&str] = &[
    "assertequal",
    "assertequals",
    "assert_equal",
    "assert.equal",
    "assert.areequal",
    "assert.strictequal",
    "assert.deepequal",
    "assert.deepstrictequal",
    "require.equal",
];

/// An assertion expression or statement extracted from a Tree-sitter AST.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssertionHit {
    /// 1-based inclusive start line of the assertion node.
    pub line: usize,
    /// 1-based inclusive end line of the assertion node.
    pub end_line: usize,
    /// Whether the assertion is tautological (e.g., `assert!(true)`, `assert_eq!(1, 1)`).
    pub is_vacuous: bool,
}

/// Extract all assertion statements/expressions from a parsed Tree-sitter tree.
pub(crate) fn collect_assertions_in_tree(
    tree: &Tree,
    _spec: &'static LanguageSpec,
    source: &str,
) -> Vec<AssertionHit> {
    let walker = AssertionWalker { source };
    let mut hits = Vec::new();
    walker.walk(tree.root_node(), &mut hits);
    hits
}

/// Remove common leading indentation from a diff hunk snippet (used for Python).
pub(crate) fn dedent_snippet(snippet: &str) -> String {
    let min_indent = snippet
        .split('\n')
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            line.bytes()
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count()
        })
        .min()
        .unwrap_or(0);
    if min_indent == 0 {
        return snippet.to_string();
    }
    snippet
        .split('\n')
        .map(|line| {
            let trim_len = line
                .bytes()
                .take(min_indent)
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
            &line[trim_len..]
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct AssertionWalker<'a> {
    source: &'a str,
}

impl AssertionWalker<'_> {
    fn walk(&self, node: Node<'_>, out: &mut Vec<AssertionHit>) {
        if let Some(hit) = self.classify(node) {
            out.push(hit);
            return;
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child, out);
        }
    }

    fn classify(&self, node: Node<'_>) -> Option<AssertionHit> {
        let hit = |is_vacuous| AssertionHit {
            line: node.start_position().row + 1,
            end_line: node.end_position().row + 1,
            is_vacuous,
        };

        if node.kind() == "macro_invocation" {
            return classify_rust_macro_assertion(node, self.source).map(hit);
        }
        if node.kind() == "assert_statement" {
            let mut cursor = node.walk();
            let is_vacuous = node
                .named_children(&mut cursor)
                .next()
                .is_some_and(|cond| is_vacuous_bool_expr(cond, self.source));
            return Some(hit(is_vacuous));
        }
        if let Some(is_vacuous) = classify_expect_chain(node, self.source) {
            return Some(hit(is_vacuous));
        }
        self.classify_call(node).map(hit)
    }

    fn classify_call(&self, node: Node<'_>) -> Option<bool> {
        if !is_call_node_kind(node.kind()) {
            return None;
        }
        let callee_raw = extract_callee_text(node, self.source)?;
        let callee = callee_raw.to_ascii_lowercase();
        let args = call_argument_nodes(node);

        if matches_callee(&callee, TRUE_ASSERT_CALLEES) {
            return Some(check_bool_call_args(&callee, &args, true, self.source));
        }
        if matches_callee(&callee, FALSE_ASSERT_CALLEES) {
            return Some(check_bool_call_args(&callee, &args, false, self.source));
        }
        if matches_callee(&callee, EQUAL_ASSERT_CALLEES) {
            return Some(check_equal_call_args(&callee, &args, self.source));
        }
        let is_assertion = callee.starts_with("assert")
            || (callee.starts_with("require.") && !callee.starts_with("require.resolve"))
            || callee.starts_with("expect")
            || callee.starts_with("pytest.raises")
            || callee.contains(".assert")
            || callee.ends_with(".should")
            || callee.contains(".should.")
            || callee.contains(".should_")
            || callee.contains("::assert")
            || callee.starts_with("t.error")
            || callee.starts_with("t.fatal");
        is_assertion.then_some(false)
    }
}

fn classify_rust_macro_assertion(node: Node<'_>, source: &str) -> Option<bool> {
    let macro_name = node
        .child_by_field_name("macro")?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim();
    let short = macro_name.rsplit("::").next().unwrap_or(macro_name);
    let base = short.strip_prefix("debug_").unwrap_or(short);
    if !base.starts_with("assert") {
        return None;
    }
    let Some(token_tree) = child_by_kind(node, "token_tree") else {
        return Some(false);
    };
    let args = split_rust_token_tree_args(token_tree);
    let is_vacuous = match base {
        "assert" => args
            .first()
            .is_some_and(|tokens| is_vacuous_rust_bool_tokens(tokens, source)),
        "assert_eq" => args.len() >= 2 && same_rust_token_constant(&args[0], &args[1], source),
        _ => false,
    };
    Some(is_vacuous)
}

fn split_rust_token_tree_args<'tree>(token_tree: Node<'tree>) -> Vec<Vec<Node<'tree>>> {
    let count = token_tree.child_count();
    if count < 2 {
        return Vec::new();
    }
    let mut args = Vec::new();
    let mut current = Vec::new();
    for idx in 1..count - 1 {
        let Some(child) = token_tree.child(idx) else {
            continue;
        };
        if is_comment_node_kind(child.kind()) {
            continue;
        }
        if child.kind() == "," {
            args.push(std::mem::take(&mut current));
        } else {
            current.push(child);
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn unwrap_rust_paren_tokens<'tree>(mut tokens: Vec<Node<'tree>>) -> Vec<Node<'tree>> {
    while tokens.len() == 1 && tokens[0].kind() == "token_tree" {
        let tree = tokens[0];
        let count = tree.child_count();
        let is_paren = count >= 2
            && tree.child(0).is_some_and(|c| c.kind() == "(")
            && tree.child(count - 1).is_some_and(|c| c.kind() == ")");
        if !is_paren {
            break;
        }
        tokens = (1..count - 1)
            .filter_map(|idx| tree.child(idx))
            .filter(|node| !is_comment_node_kind(node.kind()))
            .collect();
    }
    tokens
}

fn is_vacuous_rust_bool_tokens(raw_tokens: &[Node<'_>], source: &str) -> bool {
    let tokens = unwrap_rust_paren_tokens(raw_tokens.to_vec());
    if tokens.len() == 1 {
        return node_text(tokens[0], source).is_some_and(|t| t == "true");
    }
    if tokens.len() >= 2 && node_text(tokens[0], source) == Some("!") {
        let inner = unwrap_rust_paren_tokens(tokens[1..].to_vec());
        if inner.len() == 1 && node_text(inner[0], source) == Some("false") {
            return true;
        }
    }
    if let Some(eq_idx) = tokens
        .iter()
        .position(|tok| node_text(*tok, source) == Some("=="))
    {
        return same_rust_token_constant(&tokens[..eq_idx], &tokens[eq_idx + 1..], source);
    }
    false
}

fn same_rust_token_constant(left: &[Node<'_>], right: &[Node<'_>], source: &str) -> bool {
    let (Some(a), Some(b)) = (
        canonical_rust_token_constant(left, source),
        canonical_rust_token_constant(right, source),
    ) else {
        return false;
    };
    a == b
}

fn canonical_rust_token_constant(raw_tokens: &[Node<'_>], source: &str) -> Option<String> {
    let tokens = unwrap_rust_paren_tokens(raw_tokens.to_vec());
    if tokens.len() == 2
        && node_text(tokens[0], source) == Some("-")
        && is_number_literal_kind(tokens[1].kind())
    {
        let num = node_text(tokens[1], source)?.replace('_', "");
        return Some(format!("num:-{num}"));
    }
    if tokens.len() == 1 {
        return canonical_expr_constant(tokens[0], source);
    }
    None
}

fn classify_expect_chain(node: Node<'_>, source: &str) -> Option<bool> {
    if node.kind() != "call_expression" {
        return None;
    }
    let func = node.child_by_field_name("function")?;
    if func.kind() != "member_expression" {
        return None;
    }
    let matcher = func
        .child_by_field_name("property")?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim()
        .to_ascii_lowercase();

    let (expect_call, negated) =
        unwrap_expect_receiver(func.child_by_field_name("object")?, source)?;
    let lhs_args = call_argument_nodes(expect_call);
    let lhs = lhs_args.first().copied()?;
    if negated {
        return Some(false);
    }
    let rhs_args = call_argument_nodes(node);
    let is_vacuous = match matcher.as_str() {
        "tobe" | "toequal" | "tostrictequal" | "toeq" => {
            rhs_args.first().copied().is_some_and(|rhs| {
                same_expr_constant(lhs, rhs, source)
                    || (is_vacuous_bool_expr(lhs, source) && is_bool_literal(rhs, source, true))
            })
        }
        "tobetruthy" => is_vacuous_bool_expr(lhs, source),
        "tobefalsy" => is_bool_literal(lhs, source, false),
        _ => false,
    };
    Some(is_vacuous)
}

fn unwrap_expect_receiver<'tree>(node: Node<'tree>, source: &str) -> Option<(Node<'tree>, bool)> {
    if node.kind() == "call_expression"
        && node
            .child_by_field_name("function")
            .and_then(|f| node_text(f, source))
            == Some("expect")
    {
        return Some((node, false));
    }
    if node.kind() == "member_expression" {
        let prop = node
            .child_by_field_name("property")
            .and_then(|p| node_text(p, source));
        let inner = node.child_by_field_name("object")?;
        let (call, inner_neg) = unwrap_expect_receiver(inner, source)?;
        return Some((call, inner_neg || prop == Some("not")));
    }
    None
}

fn matches_callee(callee: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|pat| {
        callee == *pat
            || callee.strip_suffix(pat).is_some_and(|prefix| {
                prefix.ends_with('.') || prefix.ends_with("->") || prefix.ends_with("::")
            })
    })
}

fn check_bool_call_args(
    callee: &str,
    args: &[Node<'_>],
    expected_true: bool,
    source: &str,
) -> bool {
    let matches_target = |expr: Node<'_>| {
        if expected_true {
            is_vacuous_bool_expr(expr, source)
        } else {
            is_bool_literal(expr, source, false)
        }
    };
    if args.first().copied().is_some_and(matches_target) {
        return true;
    }
    args.len() >= 2 && has_leading_context_arg(callee, args[0], source) && matches_target(args[1])
}

fn check_equal_call_args(callee: &str, args: &[Node<'_>], source: &str) -> bool {
    if args.len() >= 2 && same_expr_constant(args[0], args[1], source) {
        return true;
    }
    args.len() >= 3
        && has_leading_context_arg(callee, args[0], source)
        && same_expr_constant(args[1], args[2], source)
}

fn has_leading_context_arg(callee: &str, first_arg: Node<'_>, source: &str) -> bool {
    let arg = unwrap_argument_wrapper(first_arg);
    let is_testify = callee.starts_with("assert.") || callee.starts_with("require.");
    is_string_literal_kind(arg.kind())
        || (is_testify
            && (arg.kind() == IDENTIFIER_KIND
                || (is_call_node_kind(arg.kind())
                    && extract_callee_text(arg, source)
                        .is_some_and(|text| text.ends_with(".T") || text == "T"))))
}

fn is_vacuous_bool_expr(node: Node<'_>, source: &str) -> bool {
    let expr = unwrap_argument_wrapper(node);
    if is_bool_literal(expr, source, true) {
        return true;
    }
    if matches!(
        expr.kind(),
        "not_operator" | "unary_expression" | "prefix_unary_expression"
    ) {
        let is_neg = expr.kind() == "not_operator"
            || expr
                .child_by_field_name("operator")
                .or_else(|| expr.child(0))
                .and_then(|op| node_text(op, source))
                == Some("!");
        if is_neg {
            let mut cursor = expr.walk();
            if let Some(operand) = expr
                .child_by_field_name("argument")
                .or_else(|| expr.child_by_field_name("operand"))
                .or_else(|| expr.named_children(&mut cursor).next())
            {
                return is_bool_literal(operand, source, false);
            }
        }
    }
    if matches!(expr.kind(), "binary_expression" | "comparison_operator") {
        return is_constant_equality_expr(expr, source);
    }
    false
}

fn is_constant_equality_expr(expr: Node<'_>, source: &str) -> bool {
    if expr.kind() == "comparison_operator" {
        let mut cursor = expr.walk();
        let named: Vec<Node<'_>> = expr
            .named_children(&mut cursor)
            .filter(|c| !is_comment_node_kind(c.kind()))
            .collect();
        if named.len() != 2 {
            return false;
        }
        let op_ok = (0..expr.child_count())
            .filter_map(|i| expr.child(i))
            .any(|c| !c.is_named() && node_text(c, source) == Some("=="));
        return op_ok && same_expr_constant(named[0], named[1], source);
    }
    let Some(op) = expr
        .child_by_field_name("operator")
        .and_then(|o| node_text(o, source))
    else {
        return false;
    };
    if !matches!(op, "==" | "===") {
        return false;
    }
    let (Some(left), Some(right)) = (
        expr.child_by_field_name("left"),
        expr.child_by_field_name("right"),
    ) else {
        return false;
    };
    same_expr_constant(left, right, source)
}

fn is_bool_literal(node: Node<'_>, source: &str, expected: bool) -> bool {
    let expr = unwrap_argument_wrapper(node);
    let target = if expected { "true" } else { "false" };
    let is_bool_node = matches!(
        expr.kind(),
        "true" | "false" | "boolean_literal" | "boolean" | IDENTIFIER_KIND
    );
    is_bool_node
        && node_text(expr, source).is_some_and(|text| text.trim().eq_ignore_ascii_case(target))
}

fn same_expr_constant(left: Node<'_>, right: Node<'_>, source: &str) -> bool {
    let (Some(a), Some(b)) = (
        canonical_expr_constant(left, source),
        canonical_expr_constant(right, source),
    ) else {
        return false;
    };
    a == b
}

fn canonical_expr_constant(node: Node<'_>, source: &str) -> Option<String> {
    let expr = unwrap_argument_wrapper(node);
    if is_bool_literal(expr, source, true) {
        return Some("bool:true".to_string());
    }
    if is_bool_literal(expr, source, false) {
        return Some("bool:false".to_string());
    }
    if matches!(
        expr.kind(),
        "unary_expression" | "unary_operator" | "prefix_unary_expression"
    ) && expr
        .child_by_field_name("operator")
        .or_else(|| expr.child(0))
        .and_then(|o| node_text(o, source))
        == Some("-")
    {
        let mut cursor = expr.walk();
        let inner = expr
            .child_by_field_name("argument")
            .or_else(|| expr.child_by_field_name("operand"))
            .or_else(|| expr.named_children(&mut cursor).next())?;
        if is_number_literal_kind(inner.kind()) {
            let num = node_text(inner, source)?.trim().replace('_', "");
            return Some(format!("num:-{num}"));
        }
    }
    if is_number_literal_kind(expr.kind()) {
        let num = node_text(expr, source)?.trim().replace('_', "");
        return Some(format!("num:{num}"));
    }
    if is_string_literal_kind(expr.kind()) {
        return decode_ast_string_literal(expr, source).map(|inner| format!("str:{inner}"));
    }
    None
}

fn node_text<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    node.utf8_text(source.as_bytes()).ok()
}

#[cfg(test)]
mod tests {
    use super::super::specs::LanguageFamily;
    use super::*;

    fn parse_and_collect(
        language: tree_sitter::Language,
        family: LanguageFamily,
        source: &str,
    ) -> Vec<AssertionHit> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(source, None).unwrap();
        collect_assertions_in_tree(&tree, family.spec(), source)
    }

    #[test]
    fn does_not_classify_throw_new_assertion_error_as_assertion() {
        let java = "class T { void f() { throw new AssertionError(\"x\"); } }";
        assert!(
            parse_and_collect(
                tree_sitter_java::LANGUAGE.into(),
                LanguageFamily::Java,
                java
            )
            .is_empty()
        );

        let ts = "function f() { throw new AssertionError(\"x\"); }";
        assert!(
            parse_and_collect(
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                LanguageFamily::JavaScriptTypeScript,
                ts
            )
            .is_empty()
        );

        let cs = "class T { void F() { throw new AssertionError(\"x\"); } }";
        assert!(
            parse_and_collect(
                tree_sitter_c_sharp::LANGUAGE.into(),
                LanguageFamily::CSharp,
                cs
            )
            .is_empty()
        );
    }
}
