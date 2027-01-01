//! Multi-language Tree-sitter assertion extraction and vacuous-assertion classification.

use tree_sitter::{Node, Tree};

use super::ast::{IDENTIFIER_KIND, child_by_kind, is_comment_node_kind};
use super::calls::{
    call_argument_nodes, extract_callee_text, is_call_node_kind, strip_generic_args,
    unwrap_argument_wrapper,
};
use super::literals::decode_ast_string_literal;
use super::node_kinds::{is_number_literal_kind, is_string_literal_kind};
use super::specs::{LanguageFamily, LanguageSpec};

#[derive(Clone, Copy)]
enum KnownAssertKind {
    Bool(bool),
    Equal(bool),
}

const KNOWN_ASSERT_CALLEES: &[(&[&str], KnownAssertKind)] = &[
    (
        &[
            "assert",
            "assert.ok",
            "asserttrue",
            "assert_true",
            "assert.true",
            "assert.istrue",
            "require.true",
        ],
        KnownAssertKind::Bool(true),
    ),
    (
        &[
            "assertfalse",
            "assert_false",
            "assert.false",
            "assert.isfalse",
            "require.false",
        ],
        KnownAssertKind::Bool(false),
    ),
    (
        &[
            "assertequal",
            "assertequals",
            "assert_equal",
            "assert.equal",
            "assert.areequal",
            "assert.strictequal",
            "assert.deepequal",
            "assert.deepstrictequal",
            "require.equal",
        ],
        KnownAssertKind::Equal(true),
    ),
    (
        &[
            "assertnotequal",
            "assertnotequals",
            "assert_not_equal",
            "assert.notequal",
            "assert.arenotequal",
            "assert.notstrictequal",
            "assert.notdeepequal",
            "assert.notdeepstrictequal",
            "require.notequal",
        ],
        KnownAssertKind::Equal(false),
    ),
];

/// An assertion expression or statement extracted from a Tree-sitter AST.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssertionHit {
    pub line: usize,
    pub end_line: usize,
    pub is_vacuous: bool,
}

/// Extract all assertion statements/expressions from a parsed Tree-sitter tree.
pub(crate) fn collect_assertions_in_tree(
    tree: &Tree,
    spec: &'static LanguageSpec,
    source: &str,
) -> Vec<AssertionHit> {
    let mut hits = Vec::new();
    AssertionWalker { source, spec }.walk(tree.root_node(), &mut hits);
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
            let trim = line
                .bytes()
                .take(min_indent)
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
            &line[trim..]
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct AssertionWalker<'a> {
    source: &'a str,
    spec: &'static LanguageSpec,
}

impl AssertionWalker<'_> {
    fn walk(&self, node: Node<'_>, out: &mut Vec<AssertionHit>) {
        if let Some(hit) = self.classify(node) {
            out.push(hit);
            self.walk_nested_closures(node, out);
            return;
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child, out);
        }
    }

    fn walk_nested_closures(&self, node: Node<'_>, out: &mut Vec<AssertionHit>) {
        if let Some(func) = node.child_by_field_name("function")
            && func.kind() == "member_expression"
            && let Some(obj) = func.child_by_field_name("object")
            && let Some((expect_call, _)) = unwrap_expect_receiver(obj, self.source)
        {
            for arg in call_argument_nodes(expect_call) {
                self.walk_closures_in_expr(arg, out);
            }
        }
        for arg in call_argument_nodes(node) {
            self.walk_closures_in_expr(arg, out);
        }
    }

    fn walk_closures_in_expr(&self, node: Node<'_>, out: &mut Vec<AssertionHit>) {
        let is_closure = matches!(
            node.kind(),
            "arrow_function"
                | "function_expression"
                | "function"
                | "lambda"
                | "lambda_expression"
                | "anonymous_method_expression"
                | "closure_expression"
                | "func_literal"
        );
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if is_closure {
                self.walk(child, out);
            } else {
                self.walk_closures_in_expr(child, out);
            }
        }
    }

    fn classify(&self, node: Node<'_>) -> Option<AssertionHit> {
        let hit = |is_vacuous| AssertionHit {
            line: node.start_position().row + 1,
            end_line: node.end_position().row + 1,
            is_vacuous,
        };
        if node.kind() == "macro_invocation" {
            return classify_rust_macro_assertion(node, self.spec, self.source).map(hit);
        }
        if node.kind() == "assert_statement" {
            let mut cursor = node.walk();
            let vacuous = node
                .named_children(&mut cursor)
                .find(|c| !is_comment_node_kind(c.kind()))
                .is_some_and(|cond| is_vacuous_bool_expr(cond, self.spec, self.source));
            return Some(hit(vacuous));
        }
        if let Some(vacuous) = classify_expect_chain(node, self.spec, self.source) {
            return Some(hit(vacuous));
        }
        self.classify_call(node).map(hit)
    }

    fn classify_call(&self, node: Node<'_>) -> Option<bool> {
        if !is_call_node_kind(node.kind()) {
            return None;
        }
        let callee_raw = extract_callee_text(node, self.source)?;
        let callee = strip_generic_args(&callee_raw).to_ascii_lowercase();
        let args = call_argument_nodes(node);

        for &(patterns, kind) in KNOWN_ASSERT_CALLEES {
            if matches_callee(&callee, patterns) {
                return Some(match kind {
                    KnownAssertKind::Bool(expected) => {
                        check_bool_call_args(&callee, &args, expected, self.spec, self.source)
                    }
                    KnownAssertKind::Equal(expect_eq) => {
                        check_equal_call_args(&callee, &args, expect_eq, self.spec, self.source)
                    }
                });
            }
        }

        let is_go = self.spec.family == LanguageFamily::Go;
        let is_assertion = starts_with_keyword_boundary(&callee_raw, "assert")
            || starts_with_keyword_boundary(&callee_raw, "expect")
            || has_qualified_assert_segment(&callee_raw)
            || callee.starts_with("pytest.raises")
            || callee.ends_with(".should")
            || callee.contains(".should.")
            || callee.contains(".should_")
            || (is_go
                && (callee.starts_with("require.")
                    || matches!(
                        callee.as_str(),
                        "t.error" | "t.errorf" | "t.fatal" | "t.fatalf"
                    )));
        is_assertion.then_some(false)
    }
}

fn starts_with_keyword_boundary(text: &str, keyword: &str) -> bool {
    let Some(prefix) = text.get(..keyword.len()) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case(keyword) {
        return false;
    }
    match text[keyword.len()..].chars().next() {
        None | Some('.' | ':' | '_' | '<') => true,
        Some(next) => {
            next.is_ascii_uppercase()
                && prefix.as_bytes().last().is_some_and(u8::is_ascii_lowercase)
        }
    }
}

fn has_qualified_assert_segment(callee_raw: &str) -> bool {
    callee_raw
        .split(['.', ':'])
        .skip(1)
        .any(|seg| !seg.is_empty() && starts_with_keyword_boundary(seg, "assert"))
}

fn classify_rust_macro_assertion(
    node: Node<'_>,
    spec: &LanguageSpec,
    source: &str,
) -> Option<bool> {
    let macro_name = node_text(node.child_by_field_name("macro")?, source)?.trim();
    let short = macro_name.rsplit("::").next().unwrap_or(macro_name);
    let base = short.strip_prefix("debug_").unwrap_or(short);
    if !starts_with_keyword_boundary(base, "assert") {
        return None;
    }
    let Some(tree) = child_by_kind(node, "token_tree") else {
        return Some(false);
    };
    let args = split_rust_token_tree_args(tree);
    let vacuous = match base {
        "assert" => args
            .first()
            .is_some_and(|toks| is_vacuous_rust_bool_tokens(toks, spec, source)),
        "assert_eq" | "assert_ne" => {
            args.len() >= 2
                && compare_rust_token_constants(
                    &args[0],
                    &args[1],
                    spec,
                    source,
                    base == "assert_eq",
                )
        }
        _ => false,
    };
    Some(vacuous)
}

fn split_rust_token_tree_args<'tree>(tree: Node<'tree>) -> Vec<Vec<Node<'tree>>> {
    let mut args = Vec::new();
    let mut cur = Vec::new();
    for idx in 1..tree.child_count().saturating_sub(1) {
        let Some(child) = tree.child(idx) else {
            continue;
        };
        if is_comment_node_kind(child.kind()) {
            continue;
        }
        if child.kind() == "," {
            args.push(std::mem::take(&mut cur));
        } else {
            cur.push(child);
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

fn unwrap_rust_paren_tokens<'tree>(mut tokens: Vec<Node<'tree>>) -> Vec<Node<'tree>> {
    while tokens.len() == 1 && tokens[0].kind() == "token_tree" {
        let tree = tokens[0];
        let n = tree.child_count();
        if n < 2
            || tree.child(0).is_none_or(|c| c.kind() != "(")
            || tree.child(n - 1).is_none_or(|c| c.kind() != ")")
        {
            break;
        }
        tokens = (1..n - 1)
            .filter_map(|i| tree.child(i))
            .filter(|c| !is_comment_node_kind(c.kind()))
            .collect();
    }
    tokens
}

fn is_vacuous_rust_bool_tokens(raw_tokens: &[Node<'_>], spec: &LanguageSpec, source: &str) -> bool {
    let tokens = unwrap_rust_paren_tokens(raw_tokens.to_vec());
    if tokens.len() == 1 {
        return node_text(tokens[0], source) == Some("true");
    }
    if tokens.len() >= 2 && node_text(tokens[0], source) == Some("!") {
        let inner = unwrap_rust_paren_tokens(tokens[1..].to_vec());
        return inner.len() == 1 && node_text(inner[0], source) == Some("false");
    }
    if let Some((idx, expect_eq)) =
        tokens
            .iter()
            .enumerate()
            .find_map(|(i, t)| match node_text(*t, source) {
                Some("==") => Some((i, true)),
                Some("!=") => Some((i, false)),
                _ => None,
            })
    {
        return compare_rust_token_constants(
            &tokens[..idx],
            &tokens[idx + 1..],
            spec,
            source,
            expect_eq,
        );
    }
    false
}

fn compare_rust_token_constants(
    left: &[Node<'_>],
    right: &[Node<'_>],
    spec: &LanguageSpec,
    source: &str,
    expect_equal: bool,
) -> bool {
    let (Some(a), Some(b)) = (
        rust_token_const(left, spec, source),
        rust_token_const(right, spec, source),
    ) else {
        return false;
    };
    compare_consts(&a, &b, spec.family, expect_equal, true)
}

fn rust_token_const(tokens: &[Node<'_>], spec: &LanguageSpec, source: &str) -> Option<ConstVal> {
    let tokens = unwrap_rust_paren_tokens(tokens.to_vec());
    if tokens.len() == 2
        && node_text(tokens[0], source) == Some("-")
        && is_number_literal_kind(tokens[1].kind())
    {
        return parse_number(node_text(tokens[1], source)?, true);
    }
    (tokens.len() == 1)
        .then(|| expr_const(tokens[0], spec, source))
        .flatten()
}

fn classify_expect_chain(node: Node<'_>, spec: &LanguageSpec, source: &str) -> Option<bool> {
    if node.kind() != "call_expression" {
        return None;
    }
    let func = node.child_by_field_name("function")?;
    if func.kind() != "member_expression" {
        return None;
    }
    let matcher = node_text(func.child_by_field_name("property")?, source)?
        .trim()
        .to_ascii_lowercase();
    let (expect_call, negated) =
        unwrap_expect_receiver(func.child_by_field_name("object")?, source)?;
    let lhs = *call_argument_nodes(expect_call).first()?;
    let rhs_args = call_argument_nodes(node);
    let vacuous = match matcher.as_str() {
        "tobe" | "toequal" | "tostrictequal" | "toeq" => {
            rhs_args.first().copied().is_some_and(|rhs| {
                compare_expr_constants(lhs, rhs, spec, source, !negated, true)
                    || (is_vacuous_bool_expr(lhs, spec, source)
                        && is_bool_literal(rhs, spec.family, source, !negated))
            })
        }
        "tobetruthy" if !negated => is_vacuous_bool_expr(lhs, spec, source),
        "tobefalsy" if negated => is_vacuous_bool_expr(lhs, spec, source),
        "tobetruthy" | "tobefalsy" => is_bool_literal(lhs, spec.family, source, false),
        _ => false,
    };
    Some(vacuous)
}

fn unwrap_expect_receiver<'tree>(node: Node<'tree>, source: &str) -> Option<(Node<'tree>, bool)> {
    if node.kind() == "call_expression"
        && node
            .child_by_field_name("function")
            .and_then(|f| node_text(f, source))
            .is_some_and(|c| c == "expect" || c.ends_with(".expect"))
    {
        return Some((node, false));
    }
    if node.kind() == "member_expression" {
        let prop = node
            .child_by_field_name("property")
            .and_then(|p| node_text(p, source));
        let (call, neg) = unwrap_expect_receiver(node.child_by_field_name("object")?, source)?;
        return Some((call, neg ^ (prop == Some("not"))));
    }
    None
}

fn matches_callee(callee: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|&pat| {
        callee == pat
            || callee
                .strip_suffix(pat)
                .is_some_and(|p| p.ends_with('.') || p.ends_with("::"))
    })
}

fn check_bool_call_args(
    callee: &str,
    args: &[Node<'_>],
    expected_true: bool,
    spec: &LanguageSpec,
    source: &str,
) -> bool {
    let check = |expr: Node<'_>| {
        if expected_true {
            is_vacuous_bool_expr(expr, spec, source)
        } else {
            is_bool_literal(expr, spec.family, source, false)
        }
    };
    args.first().copied().is_some_and(check)
        || (args.len() >= 2
            && has_leading_context_arg(callee, args[0], spec.family, source)
            && check(args[1]))
}

fn check_equal_call_args(
    callee: &str,
    args: &[Node<'_>],
    expect_equal: bool,
    spec: &LanguageSpec,
    source: &str,
) -> bool {
    let strict = spec.family != LanguageFamily::JavaScriptTypeScript || callee.contains("strict");
    if args.len() >= 3 && has_leading_context_arg(callee, args[0], spec.family, source) {
        if compare_expr_constants(args[1], args[2], spec, source, expect_equal, strict) {
            return true;
        }
        // JUnit 5 trailing-message overload: `assertEquals("a", "a", "msg")`.
        return spec.family == LanguageFamily::Java
            && is_string_literal_kind(unwrap_argument_wrapper(args[2]).kind())
            && (expect_equal
                || !compare_expr_constants(args[1], args[2], spec, source, true, strict))
            && compare_expr_constants(args[0], args[1], spec, source, expect_equal, strict);
    }
    args.len() >= 2 && compare_expr_constants(args[0], args[1], spec, source, expect_equal, strict)
}

fn has_leading_context_arg(
    callee: &str,
    first_arg: Node<'_>,
    family: LanguageFamily,
    source: &str,
) -> bool {
    let arg = unwrap_argument_wrapper(first_arg);
    match family {
        LanguageFamily::Go => {
            (callee.starts_with("assert.") || callee.starts_with("require."))
                && (arg.kind() == IDENTIFIER_KIND
                    || (is_call_node_kind(arg.kind())
                        && extract_callee_text(arg, source)
                            .is_some_and(|t| t == "T" || t.ends_with(".T"))))
        }
        LanguageFamily::Java => is_string_literal_kind(arg.kind()),
        _ => false,
    }
}

fn unary_op_and_operand<'tree, 'src>(
    expr: Node<'tree>,
    source: &'src str,
) -> Option<(&'src str, Node<'tree>)> {
    if !matches!(
        expr.kind(),
        "not_operator" | "unary_expression" | "unary_operator" | "prefix_unary_expression"
    ) {
        return None;
    }
    let op = if expr.kind() == "not_operator" {
        "!"
    } else {
        node_text(
            expr.child_by_field_name("operator")
                .or_else(|| expr.child(0))?,
            source,
        )?
    };
    let mut cursor = expr.walk();
    let operand = expr
        .child_by_field_name("argument")
        .or_else(|| expr.child_by_field_name("operand"))
        .or_else(|| expr.named_children(&mut cursor).next())?;
    Some((op, operand))
}

fn is_vacuous_bool_expr(node: Node<'_>, spec: &LanguageSpec, source: &str) -> bool {
    let expr = unwrap_argument_wrapper(node);
    if is_bool_literal(expr, spec.family, source, true) {
        return true;
    }
    if let Some(("!", operand)) = unary_op_and_operand(expr, source) {
        return is_bool_literal(operand, spec.family, source, false);
    }
    matches!(expr.kind(), "binary_expression" | "comparison_operator")
        && is_constant_equality_expr(expr, spec, source)
}

fn is_constant_equality_expr(expr: Node<'_>, spec: &LanguageSpec, source: &str) -> bool {
    let (left, right, op) = if expr.kind() == "comparison_operator" {
        let mut cursor = expr.walk();
        let named: Vec<Node<'_>> = expr
            .named_children(&mut cursor)
            .filter(|c| !is_comment_node_kind(c.kind()))
            .collect();
        if named.len() != 2 {
            return false;
        }
        let Some(op) = (0..expr.child_count())
            .filter_map(|i| expr.child(i))
            .filter(|c| !c.is_named())
            .find_map(|c| node_text(c, source).filter(|&t| matches!(t, "==" | "!=")))
        else {
            return false;
        };
        (named[0], named[1], op)
    } else {
        let (Some(left), Some(right), Some(op)) = (
            expr.child_by_field_name("left"),
            expr.child_by_field_name("right"),
            expr.child_by_field_name("operator")
                .and_then(|o| node_text(o, source)),
        ) else {
            return false;
        };
        (left, right, op)
    };
    let (expect_eq, strict) = match op {
        "==" => (true, spec.family != LanguageFamily::JavaScriptTypeScript),
        "===" => (true, true),
        "!=" => (false, spec.family != LanguageFamily::JavaScriptTypeScript),
        "!==" => (false, true),
        _ => return false,
    };
    compare_expr_constants(left, right, spec, source, expect_eq, strict)
}

fn is_bool_literal(node: Node<'_>, family: LanguageFamily, source: &str, expected: bool) -> bool {
    let expr = unwrap_argument_wrapper(node);
    let target = match (family, expected) {
        (LanguageFamily::Python, true) => "True",
        (LanguageFamily::Python, false) => "False",
        (_, true) => "true",
        (_, false) => "false",
    };
    let is_bool = matches!(expr.kind(), "true" | "false" | "boolean_literal")
        || (matches!(family, LanguageFamily::Rust | LanguageFamily::Lean)
            && expr.kind() == IDENTIFIER_KIND);
    is_bool && node_text(expr, source).is_some_and(|t| t.trim() == target)
}

#[derive(Debug, PartialEq)]
enum ConstVal {
    Bool(bool),
    Int(i128),
    Float(f64),
    Str(String),
}

fn compare_expr_constants(
    left: Node<'_>,
    right: Node<'_>,
    spec: &LanguageSpec,
    source: &str,
    expect_equal: bool,
    strict: bool,
) -> bool {
    let (Some(a), Some(b)) = (
        expr_const(left, spec, source),
        expr_const(right, spec, source),
    ) else {
        return false;
    };
    compare_consts(&a, &b, spec.family, expect_equal, strict)
}

fn compare_consts(
    a: &ConstVal,
    b: &ConstVal,
    family: LanguageFamily,
    expect_equal: bool,
    strict: bool,
) -> bool {
    let same_kind = std::mem::discriminant(a) == std::mem::discriminant(b);
    if !strict && !expect_equal && !same_kind {
        return false;
    }
    let eq = match (a, b) {
        (ConstVal::Bool(x), ConstVal::Bool(y)) => Some(x == y),
        (ConstVal::Str(x), ConstVal::Str(y)) => Some(x == y),
        (ConstVal::Int(x), ConstVal::Int(y)) => Some(x == y),
        (ConstVal::Float(x), ConstVal::Float(y)) => Some(x == y),
        (ConstVal::Int(i), ConstVal::Float(f)) | (ConstVal::Float(f), ConstVal::Int(i)) => {
            if f.fract() != 0.0 {
                Some(false)
            } else if (-9_007_199_254_740_992.0..=9_007_199_254_740_992.0).contains(f) {
                Some((*f as i128) == *i)
            } else {
                None
            }
        }
        (ConstVal::Bool(bl), ConstVal::Int(i)) | (ConstVal::Int(i), ConstVal::Bool(bl))
            if family == LanguageFamily::Python =>
        {
            Some(i128::from(*bl) == *i)
        }
        _ => Some(false),
    };
    eq == Some(expect_equal)
}

fn parse_number(raw: &str, neg: bool) -> Option<ConstVal> {
    const INT_SUF: &[&str] = &[
        "u128", "i128", "usize", "isize", "u64", "i64", "u32", "i32", "u16", "i16", "u8", "i8",
        "ull", "ul", "ll", "u", "l", "n",
    ];
    const FLT_SUF: &[&str] = &["f64", "f32", "f", "d", "m"];
    fn strip<'a>(s: &'a str, list: &[&str]) -> &'a str {
        let lower = s.to_ascii_lowercase();
        list.iter()
            .find(|suf| lower.ends_with(**suf) && s.len() > suf.len())
            .map_or(s, |suf| &s[..s.len() - suf.len()])
    }
    let cleaned = raw.trim().replace('_', "");
    let (neg, rest) = cleaned
        .strip_prefix('-')
        .map_or((neg, cleaned.as_str()), |s| (!neg, s));
    let (radix, body) = match rest.get(..2).map(str::to_ascii_lowercase).as_deref() {
        Some("0x") => (16, &rest[2..]),
        Some("0b") => (2, &rest[2..]),
        Some("0o") => (8, &rest[2..]),
        _ => (10, rest),
    };
    if let Ok(val) = i128::from_str_radix(strip(body, INT_SUF), radix) {
        return Some(ConstVal::Int(if neg { val.checked_neg()? } else { val }));
    }
    let fval = (radix == 10)
        .then(|| strip(body, FLT_SUF).parse::<f64>().ok())
        .flatten()?;
    fval.is_finite()
        .then(|| ConstVal::Float(if neg { -fval } else { fval }))
}

fn expr_const(node: Node<'_>, spec: &LanguageSpec, source: &str) -> Option<ConstVal> {
    let expr = unwrap_argument_wrapper(node);
    if is_bool_literal(expr, spec.family, source, true) {
        return Some(ConstVal::Bool(true));
    }
    if is_bool_literal(expr, spec.family, source, false) {
        return Some(ConstVal::Bool(false));
    }
    if let Some(("-", inner)) = unary_op_and_operand(expr, source)
        && is_number_literal_kind(inner.kind())
    {
        return parse_number(node_text(inner, source)?, true);
    }
    if is_number_literal_kind(expr.kind()) {
        return parse_number(node_text(expr, source)?, false);
    }
    if is_string_literal_kind(expr.kind()) && !spec.has_interpolation_child(expr) {
        return decode_ast_string_literal(expr, source).map(ConstVal::Str);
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

    fn assert_vacuous_cases(cases: &[(tree_sitter::Language, LanguageFamily, &str, &[bool])]) {
        for (language, family, source, expected) in cases {
            let mut parser = tree_sitter::Parser::new();
            parser.set_language(language).unwrap();
            let tree = parser.parse(source, None).unwrap();
            let actual: Vec<bool> = collect_assertions_in_tree(&tree, family.spec(), source)
                .into_iter()
                .map(|h| h.is_vacuous)
                .collect();
            assert_eq!(actual, *expected, "{family:?}: {source}");
        }
    }

    #[test]
    fn enforces_callee_boundaries_and_classifies_vacuous_assertions_across_languages() {
        let ts: tree_sitter::Language = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
        let py: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
        let rs: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let go: tree_sitter::Language = tree_sitter_go::LANGUAGE.into();
        let java: tree_sitter::Language = tree_sitter_java::LANGUAGE.into();
        let cs: tree_sitter::Language = tree_sitter_c_sharp::LANGUAGE.into();

        assert_vacuous_cases(&[
            (
                ts.clone(),
                LanguageFamily::JavaScriptTypeScript,
                "function f() { throw new AssertionError('x'); expected_output(); assertion_config(); result.expect('x'); require.context('./d', false); t.error('not go'); }",
                &[],
            ),
            (
                ts,
                LanguageFamily::JavaScriptTypeScript,
                concat!(
                    "expect(`${a()}`).toBe(`${a()}`); expect('a\\nb').toBe(\"a\\nb\"); ",
                    "expect(true).not.toBe(false); expect(1).not.toBe(2); expect(a).not.toBe(2); ",
                    "assert(true); assert(1 === 1); assert(x > 0); assert.equal(actual, 1, 1); ",
                    "assert.throws(() => { assert.strictEqual(1, 1); }); expect(() => { expect(1).toBe(1); }).toThrow();",
                ),
                &[
                    false, true, true, true, false, true, true, false, false, false, true, false,
                    true,
                ],
            ),
            (
                py,
                LanguageFamily::Python,
                "assert f\"{u}\" == f\"{u}\"\nassert 'a\\nb' == \"a\\nb\"\nassert True\nassert 1 != 2\nassert x != 2\nassert 1 != True\n",
                &[false, true, true, true, false, false],
            ),
            (
                rs,
                LanguageFamily::Rust,
                "fn f(a: i32) { assert!(TRUE); assert!(true); assert_ne!(1, 2); assert!(1 != 2); assert_ne!(a, 2); assert_ne!(1u32, 1); assert_eq!(1u64, 0x1u64); }",
                &[false, true, true, true, false, false, true],
            ),
            (
                go,
                LanguageFamily::Go,
                "package p\nfunc TestX(t *testing.T) { assert.Equal(t, 1, 1); assert.True(t, true); assert.NotEqual(t, a, 2); require.NoError(t, err); t.Errorf(\"%v\", err); t.errors() }",
                &[true, true, false, false, false],
            ),
            (
                java,
                LanguageFamily::Java,
                "class T { void f(int actual) { throw new AssertionError(\"x\"); assert /* c */ true; assertEquals(\"msg\", 1, 1); assertEquals(\"a\", \"a\", \"msg\"); assertNotEquals(\"msg\", 0, actual); } }",
                &[true, true, true, false],
            ),
            (
                cs,
                LanguageFamily::CSharp,
                "class T { void F(int a, string s) { Assert.Equal($\"{s}\", $\"{s}\"); Assert.AreNotEqual(1, 2); Assert.Equal<int>(1, 1); Assert.Equal<int>(1, a); } }",
                &[false, true, true, false],
            ),
        ]);
    }
}
