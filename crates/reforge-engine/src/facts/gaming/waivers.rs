use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::facts::context::{collect_comment_only_lines, collect_line_comments};
use crate::index::ParsedSourceFile;
use crate::lang::{
    ATTRIBUTE_ANNOTATION_KINDS, LanguageSpec, collect_comment_nodes, comment_body,
    decode_ast_string_literal, is_comment_node_kind, is_string_literal_kind,
};

use super::multi_lang::is_vacuous_word;
use super::{GamingFinding, GamingKind, push_gaming};

const RUST_BLANKET_LINTS: &[&str] = &[
    "warnings",
    "clippy::all",
    "clippy::pedantic",
    "clippy::nursery",
    "clippy::restriction",
    "clippy::style",
    "clippy::complexity",
    "clippy::perf",
    "clippy::correctness",
    "clippy::suspicious",
    "unused",
];

const ESLINT_SINGLE_WORD_RULES: &[&str] = &[
    "camelcase",
    "complexity",
    "curly",
    "eqeqeq",
    "eval",
    "indent",
    "quotes",
    "radix",
    "semi",
    "strict",
    "yoda",
];
const RUST_UNREASONED_ALLOW_LINTS: &[&str] = &[
    "dead_code",
    "unused_variables",
    "unused_imports",
    "unused_mut",
    "unused_must_use",
    "unused_results",
    "unreachable_code",
    "deprecated",
    "clippy::too_many_arguments",
    "clippy::cognitive_complexity",
    "clippy::too_many_lines",
    "clippy::type_complexity",
    "clippy::unwrap_used",
    "clippy::expect_used",
    "clippy::panic",
    "clippy::let_underscore_must_use",
    "clippy::result_unit_err",
];

pub(super) fn extract_ast_waivers(
    path: &str,
    parsed: &ParsedSourceFile,
    spec: &'static LanguageSpec,
    out: &mut Vec<GamingFinding>,
) {
    let source = parsed.file.source.as_ref();
    let line_comments = collect_line_comments(parsed, spec);
    let comment_only_lines = collect_comment_only_lines(parsed, spec);
    let mut attr_lines = BTreeSet::new();
    collect_attr_lines(parsed.tree.root_node(), source, spec, &mut attr_lines);

    for comment_node in collect_comment_nodes(&parsed.tree) {
        if spec.is_inside_inline_test_module(comment_node, source) {
            continue;
        }
        let Ok(raw) = comment_node.utf8_text(source.as_bytes()) else {
            continue;
        };
        let body = comment_body(raw);
        let msg = if raw.trim_start().starts_with('#') {
            check_hash_waiver_body(&body).flatten()
        } else {
            check_slash_waiver_body(&body).flatten()
        };
        if let Some(reason) = msg {
            push_gaming(
                out,
                GamingKind::UnreasonedWaiver,
                path,
                comment_node.start_position().row + 1,
                reason,
            );
        }
    }

    let ctx = WaiverWalkContext {
        source,
        spec,
        path,
        line_comments: &line_comments,
        comment_only_lines: &comment_only_lines,
        attr_lines: &attr_lines,
    };
    ctx.walk(parsed.tree.root_node(), out);
}

struct WaiverWalkContext<'a> {
    source: &'a str,
    spec: &'static LanguageSpec,
    path: &'a str,
    line_comments: &'a BTreeMap<usize, Vec<String>>,
    comment_only_lines: &'a BTreeSet<usize>,
    attr_lines: &'a BTreeSet<usize>,
}

impl WaiverWalkContext<'_> {
    fn walk(&self, node: Node<'_>, out: &mut Vec<GamingFinding>) {
        if (self.spec.is_inline_test_module)(node, self.source) || is_comment_node_kind(node.kind())
        {
            return;
        }
        let kind = node.kind();
        let msg = if matches!(kind, "attribute_item" | "inner_attribute_item") {
            check_rust_allow_attr(
                node,
                self.source,
                self.line_comments,
                self.comment_only_lines,
                self.attr_lines,
            )
        } else if matches!(kind, "annotation" | "marker_annotation") {
            check_suppress_warnings_annotation(
                node,
                self.source,
                self.line_comments,
                self.comment_only_lines,
                self.attr_lines,
            )
        } else if kind.contains("pragma") {
            check_pragma_warning_disable(
                node,
                self.source,
                self.line_comments,
                self.comment_only_lines,
            )
        } else {
            None
        };

        if let Some(reason) = msg {
            push_gaming(
                out,
                GamingKind::UnreasonedWaiver,
                self.path,
                node.start_position().row + 1,
                reason,
            );
        }

        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child, out);
        }
    }
}

fn collect_attr_lines(
    node: Node<'_>,
    source: &str,
    spec: &'static LanguageSpec,
    attr_lines: &mut BTreeSet<usize>,
) {
    if (spec.is_inline_test_module)(node, source) {
        return;
    }
    if ATTRIBUTE_ANNOTATION_KINDS.contains(&node.kind()) {
        for line in (node.start_position().row + 1)..=(node.end_position().row + 1) {
            attr_lines.insert(line);
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_attr_lines(child, source, spec, attr_lines);
    }
}

fn has_rationale_comment_near(
    start_line: usize,
    end_line: usize,
    line_comments: &BTreeMap<usize, Vec<String>>,
    comment_only_lines: &BTreeSet<usize>,
    attr_lines: &BTreeSet<usize>,
) -> bool {
    for line in start_line..=end_line {
        if line_comments
            .get(&line)
            .is_some_and(|items| items.iter().any(|c| has_substantive_waiver_reason(c)))
        {
            return true;
        }
    }
    let mut cursor = start_line;
    let mut saw_comment = false;
    while cursor > 1 {
        cursor -= 1;
        if comment_only_lines.contains(&cursor)
            && let Some(items) = line_comments.get(&cursor)
        {
            saw_comment = true;
            if items.iter().any(|c| has_substantive_waiver_reason(c)) {
                return true;
            }
            continue;
        }
        if !saw_comment && attr_lines.contains(&cursor) {
            continue;
        }
        break;
    }
    false
}

fn check_rust_allow_attr(
    node: Node<'_>,
    source: &str,
    line_comments: &BTreeMap<usize, Vec<String>>,
    comment_only_lines: &BTreeSet<usize>,
    attr_lines: &BTreeSet<usize>,
) -> Option<String> {
    let attr = node.named_child(0)?;
    if attr.kind() != "attribute" {
        return None;
    }
    let name = attr
        .named_child(0)?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim();
    if name != "allow" {
        return None;
    }
    let token_tree = crate::lang::child_by_kind(attr, "token_tree")?;
    if has_rust_reason_arg(token_tree, source)
        || has_rationale_comment_near(
            node.start_position().row + 1,
            node.end_position().row + 1,
            line_comments,
            comment_only_lines,
            attr_lines,
        )
    {
        return None;
    }
    let prefix = if node.kind() == "inner_attribute_item" {
        "#!"
    } else {
        "#"
    };
    let lint_list = token_tree
        .utf8_text(source.as_bytes())
        .ok()?
        .trim()
        .strip_prefix('(')?
        .strip_suffix(')')?;
    for item in lint_list.split(',') {
        let compact: String = item.chars().filter(|ch| !ch.is_whitespace()).collect();
        if compact.starts_with("reason=") {
            continue;
        }
        if compact == "clippy::all" {
            return Some(format!(
                "blanket `{prefix}[allow(clippy::all)]` suppresses all lints without scoping or substantive reason"
            ));
        }
        if compact == "warnings" {
            return Some(format!(
                "blanket `{prefix}[allow(warnings)]` suppresses all compiler warnings without substantive reason"
            ));
        }
        if RUST_BLANKET_LINTS.contains(&compact.as_str()) {
            return Some(format!(
                "blanket `{prefix}[allow({compact})]` suppresses lints without substantive reason"
            ));
        }
        if RUST_UNREASONED_ALLOW_LINTS.contains(&compact.as_str()) {
            return Some(format!(
                "unreasoned `{prefix}[allow({compact})]` suppresses lint without substantive reason"
            ));
        }
    }
    None
}

fn has_rust_reason_arg(token_tree: Node<'_>, source: &str) -> bool {
    let mut cursor = token_tree.walk();
    let children: Vec<Node<'_>> = token_tree.children(&mut cursor).collect();
    for idx in 0..children.len() {
        let is_reason = children[idx]
            .utf8_text(source.as_bytes())
            .ok()
            .map(str::trim)
            == Some("reason");
        let is_eq = children
            .get(idx + 1)
            .and_then(|n| n.utf8_text(source.as_bytes()).ok())
            .map(str::trim)
            == Some("=");
        if is_reason
            && is_eq
            && let Some(lit_node) = children.get(idx + 2)
            && let Some(reason) = decode_ast_string_literal(*lit_node, source)
            && has_substantive_waiver_reason(&reason)
        {
            return true;
        }
    }
    false
}

fn check_suppress_warnings_annotation(
    node: Node<'_>,
    source: &str,
    line_comments: &BTreeMap<usize, Vec<String>>,
    comment_only_lines: &BTreeSet<usize>,
    attr_lines: &BTreeSet<usize>,
) -> Option<String> {
    let name_node = node
        .child_by_field_name("name")
        .or_else(|| node.named_child(0))?;
    let name = name_node.utf8_text(source.as_bytes()).ok()?.trim();
    if name != "SuppressWarnings" && !name.ends_with(".SuppressWarnings") {
        return None;
    }
    if has_rationale_comment_near(
        node.start_position().row + 1,
        node.end_position().row + 1,
        line_comments,
        comment_only_lines,
        attr_lines,
    ) {
        return None;
    }
    let literals = collect_annotation_strings(node, source);
    let is_blanket =
        literals.is_empty() || literals.iter().any(|lit| lit.eq_ignore_ascii_case("all"));
    if is_blanket {
        return Some(
            "blanket `@SuppressWarnings` suppresses all compiler/analyzer warnings without substantive justification"
                .to_string(),
        );
    }
    Some(
        "`@SuppressWarnings` suppresses compiler/analyzer warnings without substantive justification"
            .to_string(),
    )
}

fn collect_annotation_strings(root: Node<'_>, source: &str) -> Vec<String> {
    let mut literals = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if is_string_literal_kind(node.kind()) {
            if let Some(decoded) = decode_ast_string_literal(node, source) {
                literals.push(decoded);
            }
            continue;
        }
        let mut cursor = node.walk();
        stack.extend(node.named_children(&mut cursor));
    }
    literals
}

fn check_pragma_warning_disable(
    node: Node<'_>,
    source: &str,
    line_comments: &BTreeMap<usize, Vec<String>>,
    comment_only_lines: &BTreeSet<usize>,
) -> Option<String> {
    let text = node.utf8_text(source.as_bytes()).ok()?.trim();
    let after_hash = text.strip_prefix('#').unwrap_or(text).trim_start();
    let after_pragma = strip_keyword_prefix(after_hash, "pragma")?;
    let after_warning = strip_keyword_prefix(after_pragma.trim_start(), "warning")?;
    let after_disable = strip_keyword_prefix(after_warning.trim_start(), "disable")?;

    let line = node.start_position().row + 1;
    let empty_attrs = BTreeSet::new();
    let has_comment_reason =
        has_rationale_comment_near(line, line, line_comments, comment_only_lines, &empty_attrs);
    if has_pragma_warning_code(after_disable) || has_comment_reason {
        return None;
    }
    Some(
        "`#pragma warning disable` suppresses warnings without a specific warning code or substantive reason"
            .to_string(),
    )
}

fn has_pragma_warning_code(code_part: &str) -> bool {
    code_part
        .split([',', ' ', '\t'])
        .map(str::trim)
        .filter(|tok| !tok.is_empty())
        .any(|tok| {
            tok.chars().all(|ch| ch.is_ascii_digit())
                || (tok.len() >= 3
                    && tok.chars().take(2).all(|ch| ch.is_ascii_alphabetic())
                    && tok.chars().any(|ch| ch.is_ascii_digit()))
        })
}

fn check_slash_waiver_body(body: &str) -> Option<Option<String>> {
    if let Some(after) = strip_keyword_prefix(body, "eslint-disable-next-line") {
        let msg = (!has_eslint_rule_or_reason(after)).then(|| {
            "bare `eslint-disable-next-line` lacks a rule name or substantive reason".to_string()
        });
        return Some(msg);
    }
    if let Some(after) = strip_keyword_prefix(body, "eslint-disable") {
        let msg = (!has_eslint_rule_or_reason(after))
            .then(|| "bare `eslint-disable` lacks a rule name or substantive reason".to_string());
        return Some(msg);
    }
    if let Some(after) = strip_keyword_prefix(body, "nolint") {
        let msg = (!has_nolint_scope_or_reason(after)).then(|| {
            "bare `//nolint` suppresses Go linters without specifying a linter or substantive reason"
                .to_string()
        });
        return Some(msg);
    }
    check_ts_directive_waiver(body)
}

fn check_ts_directive_waiver(body: &str) -> Option<Option<String>> {
    const TS_DIRECTIVES: &[(&str, &str)] = &[
        (
            "@ts-ignore",
            "`@ts-ignore` lacks a substantive explanation; prefer `@ts-expect-error` with reason",
        ),
        (
            "@ts-expect-error",
            "`@ts-expect-error` lacks a substantive explanation",
        ),
        (
            "@ts-nocheck",
            "`@ts-nocheck` disables type checking for the whole file without substantive reason",
        ),
    ];
    for &(directive, message) in TS_DIRECTIVES {
        if let Some(after) = strip_keyword_prefix(body, directive) {
            let msg = (!has_substantive_waiver_reason(after)).then(|| message.to_string());
            return Some(msg);
        }
    }
    None
}

fn check_hash_waiver_body(body: &str) -> Option<Option<String>> {
    if let Some(after) = strip_keyword_prefix(body, "noqa") {
        let msg = (!has_noqa_code_or_reason(after)).then(|| {
            "bare `# noqa` suppression lacks a rule code or substantive reason".to_string()
        });
        return Some(msg);
    }
    if let Some(after) = strip_colon_directive(body, "type", "ignore") {
        let msg = (!has_type_ignore_code_or_reason(after)).then(|| {
            "bare `# type: ignore` lacks an error code or substantive justification".to_string()
        });
        return Some(msg);
    }
    if let Some(after) = strip_colon_directive(body, "pylint", "disable") {
        let msg = (!has_pylint_rule_or_reason(after)).then(|| {
            "bare `# pylint: disable` suppression lacks a rule code or substantive reason"
                .to_string()
        });
        return Some(msg);
    }
    if let Some(after) = strip_colon_directive(body, "mypy", "ignore-errors") {
        let msg = (!has_substantive_waiver_reason(after)).then(|| {
            "`# mypy: ignore-errors` disables type checking for the whole file without substantive reason"
                .to_string()
        });
        return Some(msg);
    }
    None
}

fn strip_keyword_prefix<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(keyword)?;
    if rest
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return None;
    }
    Some(rest)
}

fn strip_colon_directive<'a>(text: &'a str, tool: &str, action: &str) -> Option<&'a str> {
    let after_tool = strip_keyword_prefix(text, tool)?;
    let after_colon = after_tool.trim_start().strip_prefix(':')?;
    strip_keyword_prefix(after_colon.trim_start(), action)
}

fn has_noqa_code_or_reason(after: &str) -> bool {
    let trimmed = after.trim_start();
    if let Some(rest) = trimmed.strip_prefix(':') {
        let code_tok = rest
            .trim_start()
            .split(|ch: char| ch.is_whitespace() || ch == ',' || ch == ';')
            .next()
            .unwrap_or("");
        if code_tok.len() >= 2
            && code_tok
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_uppercase())
            && code_tok.chars().any(|ch| ch.is_ascii_digit())
        {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn has_type_ignore_code_or_reason(after: &str) -> bool {
    let trimmed = after.trim_start();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((inside, _)) = rest.split_once(']')
    {
        let code = inside.trim();
        if !code.is_empty() && !code.eq_ignore_ascii_case("all") {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn has_pylint_rule_or_reason(after: &str) -> bool {
    let trimmed = after.trim_start();
    if let Some(rest) = trimmed
        .strip_prefix('=')
        .or_else(|| trimmed.strip_prefix(':'))
    {
        let tok = rest
            .trim_start()
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .next()
            .unwrap_or("");
        if is_specific_pylint_code(tok) {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn is_specific_pylint_code(tok: &str) -> bool {
    if tok.is_empty() || tok.eq_ignore_ascii_case("all") {
        return false;
    }
    tok.contains('-')
        || (tok.len() >= 4
            && tok
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphabetic())
            && tok.chars().any(|ch| ch.is_ascii_digit()))
}

fn has_eslint_rule_or_reason(after: &str) -> bool {
    let cleaned = after.trim();
    if let Some(first) = cleaned.split_whitespace().next() {
        let rule = first.trim_end_matches(',');
        if ESLINT_SINGLE_WORD_RULES.contains(&rule) {
            return true;
        }
        if (rule.contains('-') || rule.contains('/'))
            && rule.len() >= 4
            && rule.chars().any(|ch| ch.is_ascii_alphabetic())
            && !rule.starts_with("--")
        {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn has_nolint_scope_or_reason(after: &str) -> bool {
    let trimmed = after.trim_start();
    if let Some(rest) = trimmed.strip_prefix(':') {
        let linter = rest
            .trim_start()
            .split(|ch: char| ch.is_whitespace() || ch == ',' || ch == '/')
            .next()
            .unwrap_or("");
        if linter.len() >= 2
            && !linter.eq_ignore_ascii_case("all")
            && !is_vacuous_word(linter)
            && linter
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
        {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

/// Requires at least 3 meaningful (non-vacuous) words (or >= 6 non-ASCII
/// ideographic/script characters for CJK and other non-space-delimited languages)
/// so bare waivers or arbitrary 1-2 word excuses (`fix later`, `ok now`) are rejected.
fn has_substantive_waiver_reason(after: &str) -> bool {
    let cleaned = after
        .trim()
        .trim_start_matches([':', '=', '-', '#', '/', ';', ','])
        .trim();
    if cleaned.is_empty() {
        return false;
    }
    let non_ascii_alnum = cleaned
        .chars()
        .filter(|ch| !ch.is_ascii() && ch.is_alphanumeric())
        .count();
    if non_ascii_alnum >= 6 {
        return true;
    }
    let substantive_count = cleaned
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '-'))
        .filter(|word| {
            word.chars().count() >= 2
                && word.chars().any(char::is_alphabetic)
                && !is_vacuous_word(word)
        })
        .count();
    substantive_count >= 3
}
