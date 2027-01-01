use std::collections::BTreeSet;

use tree_sitter::Node;

use crate::facts::context::{FileCommentMap, collect_file_comments};
use crate::index::ParsedSourceFile;
use crate::lang::{
    ATTRIBUTE_ANNOTATION_KINDS, LanguageFamily, LanguageSpec, clean_block_comment_line,
    collect_comment_nodes, decode_ast_string_literal, is_comment_node_kind, is_string_literal_kind,
    rust_attribute_name_and_args,
};

use super::{
    GamingFinding, GamingKind, has_nearby_comment, has_preceding_comment, is_substantive_word,
    is_vacuous_word, push_gaming,
};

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
    comments: Option<&FileCommentMap>,
    out: &mut Vec<GamingFinding>,
) {
    let source = parsed.file.source.as_ref();
    match parsed.family {
        LanguageFamily::Python | LanguageFamily::Go | LanguageFamily::JavaScriptTypeScript => {
            extract_comment_waivers(path, parsed, spec, source, out);
        }
        LanguageFamily::Rust | LanguageFamily::Java | LanguageFamily::CSharp => {
            let Some(comments) = comments else {
                return;
            };
            let mut attr_lines = BTreeSet::new();
            if matches!(parsed.family, LanguageFamily::Rust | LanguageFamily::Java) {
                collect_attr_lines(parsed.tree.root_node(), source, spec, &mut attr_lines);
            }
            WaiverWalkContext {
                source,
                family: parsed.family,
                spec,
                path,
                comments,
                attr_lines: &attr_lines,
            }
            .walk(parsed.tree.root_node(), out);
        }
        LanguageFamily::Lean => {}
    }
}

fn extract_comment_waivers(
    path: &str,
    parsed: &ParsedSourceFile,
    spec: &'static LanguageSpec,
    source: &str,
    out: &mut Vec<GamingFinding>,
) {
    let mut lazy_comments = None;
    for comment_node in collect_comment_nodes(&parsed.tree) {
        if spec.is_inside_inline_test_item(comment_node, source) {
            continue;
        }
        let Ok(raw) = comment_node.utf8_text(source.as_bytes()) else {
            continue;
        };
        let start_line = comment_node.start_position().row + 1;
        let is_c_block = raw.trim_start().starts_with("/*");
        for (offset, line) in raw.lines().enumerate() {
            let msg = match parsed.family {
                LanguageFamily::Python => {
                    check_comment_runs(line, b'#', 1, false, check_python_waiver)
                }
                LanguageFamily::Go | LanguageFamily::JavaScriptTypeScript if is_c_block => {
                    let cleaned = clean_block_comment_line(line, true);
                    (!cleaned.is_empty())
                        .then(|| check_slash_waiver(parsed.family, &cleaned).flatten())
                        .flatten()
                }
                LanguageFamily::Go | LanguageFamily::JavaScriptTypeScript => {
                    check_comment_runs(line, b'/', 2, true, |body| {
                        check_slash_waiver(parsed.family, body)
                    })
                }
                _ => None,
            };
            if let Some(reason) = msg {
                let line_no = start_line + offset;
                let map = lazy_comments.get_or_insert_with(|| collect_file_comments(parsed, spec));
                if has_preceding_comment(line_no, map, None, |text| {
                    let trimmed = text.trim();
                    !is_waiver_directive(parsed.family, trimmed)
                        && has_substantive_waiver_reason(trimmed)
                }) {
                    continue;
                }
                push_gaming(out, GamingKind::UnreasonedWaiver, path, line_no, reason);
            }
        }
    }
}

fn is_waiver_directive(family: LanguageFamily, body: &str) -> bool {
    match family {
        LanguageFamily::Python => check_python_waiver(body).is_some(),
        LanguageFamily::Go | LanguageFamily::JavaScriptTypeScript => {
            check_slash_waiver(family, body).is_some()
        }
        _ => false,
    }
}

fn check_comment_runs(
    line: &str,
    marker: u8,
    min_run: usize,
    skip_after_colon: bool,
    mut check_body: impl FnMut(&str) -> Option<Option<String>>,
) -> Option<String> {
    let bytes = line.as_bytes();
    let mut idx = 0usize;
    while idx + min_run <= bytes.len() {
        let starts_run = bytes[idx..idx + min_run].iter().all(|&b| b == marker)
            && (idx == 0
                || (bytes[idx - 1] != marker && (!skip_after_colon || bytes[idx - 1] != b':')));
        if starts_run {
            let mut after = idx + min_run;
            while after < bytes.len() && bytes[after] == marker {
                after += 1;
            }
            if let Some(Some(reason)) = check_body(line[after..].trim()) {
                return Some(reason);
            }
            idx = after;
        } else {
            idx += 1;
        }
    }
    None
}

struct WaiverWalkContext<'a> {
    source: &'a str,
    family: LanguageFamily,
    spec: &'static LanguageSpec,
    path: &'a str,
    comments: &'a FileCommentMap,
    attr_lines: &'a BTreeSet<usize>,
}

impl WaiverWalkContext<'_> {
    fn walk(&self, node: Node<'_>, out: &mut Vec<GamingFinding>) {
        if self.spec.is_inline_test_item(node, self.source) || is_comment_node_kind(node.kind()) {
            return;
        }
        let kind = node.kind();
        let msg = match self.family {
            LanguageFamily::Rust if matches!(kind, "attribute_item" | "inner_attribute_item") => {
                (!is_rust_attr_in_test_context(node, self.source, self.spec))
                    .then(|| {
                        check_rust_allow_attr(node, self.source, self.comments, self.attr_lines)
                    })
                    .flatten()
            }
            LanguageFamily::Java if matches!(kind, "annotation" | "marker_annotation") => {
                check_suppress_warnings(node, self.source, self.comments, self.attr_lines)
            }
            LanguageFamily::CSharp if kind.contains("pragma") => {
                check_pragma_disable(node, self.source, self.comments)
            }
            _ => None,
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
        let mut c = node.walk();
        for ch in node.named_children(&mut c) {
            self.walk(ch, out);
        }
    }
}

fn is_rust_attr_in_test_context(node: Node<'_>, source: &str, spec: &'static LanguageSpec) -> bool {
    if node.kind() != "attribute_item" {
        return false;
    }
    let mut cur = node.next_sibling();
    while let Some(sib) = cur {
        if sib.kind() == "attribute_item" || is_comment_node_kind(sib.kind()) {
            cur = sib.next_sibling();
        } else {
            return spec.is_inline_test_item(sib, source);
        }
    }
    false
}

fn collect_attr_lines(
    node: Node<'_>,
    source: &str,
    spec: &'static LanguageSpec,
    attr_lines: &mut BTreeSet<usize>,
) {
    if spec.is_inline_test_item(node, source) {
        return;
    }
    if ATTRIBUTE_ANNOTATION_KINDS.contains(&node.kind()) {
        attr_lines.extend((node.start_position().row + 1)..=(node.end_position().row + 1));
    }
    let mut c = node.walk();
    for ch in node.named_children(&mut c) {
        collect_attr_lines(ch, source, spec, attr_lines);
    }
}

fn check_rust_allow_attr(
    node: Node<'_>,
    source: &str,
    comments: &FileCommentMap,
    attr_lines: &BTreeSet<usize>,
) -> Option<String> {
    let (path_node, Some(tokens)) = rust_attribute_name_and_args(node)? else {
        return None;
    };
    let attr_name = path_node.utf8_text(source.as_bytes()).ok()?.trim();
    if !matches!(attr_name, "allow" | "expect")
        || has_rust_reason_arg(&tokens, source)
        || has_nearby_comment(
            node.start_position().row + 1,
            node.end_position().row + 1,
            comments,
            Some(attr_lines),
            has_substantive_waiver_reason,
        )
    {
        return None;
    }
    let prefix = if node.kind() == "inner_attribute_item" {
        "#!"
    } else {
        "#"
    };
    for item in tokens.split(|ch| ch.kind() == ",") {
        if item.is_empty()
            || item
                .iter()
                .any(|t| matches!(t.kind(), "=" | "token_tree") || is_string_literal_kind(t.kind()))
        {
            continue;
        }
        let compact: String = item
            .iter()
            .filter_map(|t| t.utf8_text(source.as_bytes()).ok())
            .flat_map(str::chars)
            .filter(|ch| !ch.is_whitespace())
            .collect();
        if RUST_BLANKET_LINTS.contains(&compact.as_str()) {
            return Some(format!(
                "blanket `{prefix}[{attr_name}({compact})]` suppresses lints without substantive reason"
            ));
        }
        if RUST_UNREASONED_ALLOW_LINTS.contains(&compact.as_str()) {
            return Some(format!(
                "unreasoned `{prefix}[{attr_name}({compact})]` suppresses lint without substantive reason"
            ));
        }
    }
    None
}

fn has_rust_reason_arg(tokens: &[Node<'_>], source: &str) -> bool {
    tokens.split(|ch| ch.kind() == ",").any(|item| {
        item.first()
            .and_then(|n| n.utf8_text(source.as_bytes()).ok())
            .map(str::trim)
            == Some("reason")
            && item
                .get(1)
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
                .map(str::trim)
                == Some("=")
            && item
                .get(2)
                .and_then(|lit| decode_ast_string_literal(*lit, source))
                .is_some_and(|r| has_substantive_waiver_reason(&r))
    })
}

fn check_suppress_warnings(
    node: Node<'_>,
    source: &str,
    comments: &FileCommentMap,
    attr_lines: &BTreeSet<usize>,
) -> Option<String> {
    let name = node
        .child_by_field_name("name")
        .or_else(|| node.named_child(0))?
        .utf8_text(source.as_bytes())
        .ok()?
        .trim();
    if (name != "SuppressWarnings" && !name.ends_with(".SuppressWarnings"))
        || has_nearby_comment(
            node.start_position().row + 1,
            node.end_position().row + 1,
            comments,
            Some(attr_lines),
            has_substantive_waiver_reason,
        )
    {
        return None;
    }
    let mut literals = Vec::new();
    let mut stack = vec![node];
    while let Some(cur) = stack.pop() {
        if is_string_literal_kind(cur.kind()) {
            if let Some(decoded) = decode_ast_string_literal(cur, source) {
                literals.push(decoded);
            }
        } else {
            let mut c = cur.walk();
            stack.extend(cur.named_children(&mut c));
        }
    }
    if literals.is_empty() || literals.iter().any(|l| l.eq_ignore_ascii_case("all")) {
        Some("blanket `@SuppressWarnings` suppresses all compiler/analyzer warnings without substantive justification".into())
    } else {
        Some("`@SuppressWarnings` suppresses compiler/analyzer warnings without substantive justification".into())
    }
}

fn check_pragma_disable(node: Node<'_>, source: &str, comments: &FileCommentMap) -> Option<String> {
    let text = node.utf8_text(source.as_bytes()).ok()?.trim();
    let rest = strip_kw(
        text.strip_prefix('#').unwrap_or(text).trim_start(),
        "pragma",
        false,
    )?;
    let rest = strip_kw(rest.trim_start(), "warning", false)?;
    let after = strip_kw(rest.trim_start(), "disable", false)?;
    let (code_part, inline) = match after.split_once("//") {
        Some((c, cm)) => (c, Some(cm)),
        None => (after, None),
    };
    let line = node.start_position().row + 1;
    let has_code = code_part
        .split([',', ' ', '\t'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .any(|t| {
            t.chars().all(|c| c.is_ascii_digit())
                || (t.len() >= 3
                    && t.chars().take(2).all(|c| c.is_ascii_alphabetic())
                    && t.chars().any(|c| c.is_ascii_digit()))
        });
    if has_code
        || inline.is_some_and(has_substantive_waiver_reason)
        || has_nearby_comment(line, line, comments, None, has_substantive_waiver_reason)
    {
        return None;
    }
    Some("`#pragma warning disable` suppresses warnings without a specific warning code or substantive reason".into())
}

fn check_slash_waiver(family: LanguageFamily, body: &str) -> Option<Option<String>> {
    match family {
        LanguageFamily::Go => {
            let after = strip_kw(body, "nolint", false)?;
            Some((!has_nolint_scope_or_reason(after)).then(|| {
                "bare `//nolint` suppresses Go linters without specifying a linter or substantive reason".into()
            }))
        }
        LanguageFamily::JavaScriptTypeScript => {
            for dir in [
                "eslint-disable-next-line",
                "eslint-disable-line",
                "eslint-disable",
            ] {
                if let Some(after) = strip_kw(body, dir, false) {
                    return Some(
                        (!has_eslint_rule_or_reason(after)).then(|| {
                            format!("bare `{dir}` lacks a rule name or substantive reason")
                        }),
                    );
                }
            }
            for &(dir, msg) in &[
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
            ] {
                if let Some(after) = strip_kw(body, dir, false) {
                    return Some((!has_substantive_waiver_reason(after)).then(|| msg.into()));
                }
            }
            None
        }
        _ => None,
    }
}

fn check_python_waiver(body: &str) -> Option<Option<String>> {
    if let Some(after) = strip_kw(body, "noqa", true) {
        let ok = after.trim_start().strip_prefix(':').is_some_and(|rest| {
            let tok = rest
                .trim_start()
                .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
                .next()
                .unwrap_or("");
            tok.len() >= 2
                && tok.as_bytes()[0].is_ascii_uppercase()
                && tok.chars().any(|c| c.is_ascii_digit())
        }) || has_substantive_waiver_reason(after);
        return Some(
            (!ok).then(|| {
                "bare `# noqa` suppression lacks a rule code or substantive reason".into()
            }),
        );
    }
    if let Some(after) = strip_colon_directive(body, "type", "ignore") {
        let ok = after
            .trim_start()
            .strip_prefix('[')
            .and_then(|r| r.split_once(']'))
            .is_some_and(|(code, _)| {
                let c = code.trim();
                !c.is_empty() && !c.eq_ignore_ascii_case("all")
            })
            || has_substantive_waiver_reason(after);
        return Some((!ok).then(|| {
            "bare `# type: ignore` lacks an error code or substantive justification".into()
        }));
    }
    if let Some(after) = strip_colon_directive(body, "pylint", "disable") {
        let ok = after
            .trim_start()
            .strip_prefix('=')
            .or_else(|| after.trim_start().strip_prefix(':'))
            .is_some_and(|rest| {
                let tok = rest
                    .trim_start()
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .next()
                    .unwrap_or("");
                !tok.is_empty()
                    && !tok.eq_ignore_ascii_case("all")
                    && (tok.contains('-')
                        || (tok.len() >= 4
                            && tok.as_bytes()[0].is_ascii_alphabetic()
                            && tok.chars().any(|c| c.is_ascii_digit())))
            })
            || has_substantive_waiver_reason(after);
        return Some((!ok).then(|| {
            "bare `# pylint: disable` suppression lacks a rule code or substantive reason".into()
        }));
    }
    if let Some(after) = strip_colon_directive(body, "mypy", "ignore-errors") {
        return Some((!has_substantive_waiver_reason(after)).then(|| {
            "`# mypy: ignore-errors` disables type checking for the whole file without substantive reason".into()
        }));
    }
    None
}

fn strip_kw<'a>(text: &'a str, kw: &str, ignore_case: bool) -> Option<&'a str> {
    let prefix = text.get(..kw.len())?;
    let ok = if ignore_case {
        prefix.eq_ignore_ascii_case(kw)
    } else {
        prefix == kw
    };
    let rest = ok.then(|| &text[kw.len()..])?;
    (!rest
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
    .then_some(rest)
}

fn strip_colon_directive<'a>(text: &'a str, tool: &str, action: &str) -> Option<&'a str> {
    let rest = strip_kw(text, tool, false)?
        .trim_start()
        .strip_prefix(':')?;
    strip_kw(rest.trim_start(), action, false)
}

fn has_eslint_rule_or_reason(after: &str) -> bool {
    if let Some(first) = after.split_whitespace().next() {
        let rule = first.trim_end_matches(',');
        if ESLINT_SINGLE_WORD_RULES.contains(&rule)
            || ((rule.contains('-') || rule.contains('/'))
                && rule.len() >= 4
                && rule.chars().any(|c| c.is_ascii_alphabetic())
                && !rule.starts_with("--"))
        {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn has_nolint_scope_or_reason(after: &str) -> bool {
    if let Some(rest) = after.trim_start().strip_prefix(':') {
        let linter = rest
            .trim_start()
            .split(|c: char| c.is_whitespace() || c == ',' || c == '/')
            .next()
            .unwrap_or("");
        if linter.len() >= 2
            && !linter.eq_ignore_ascii_case("all")
            && !is_vacuous_word(linter)
            && linter
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn has_substantive_waiver_reason(after: &str) -> bool {
    let cleaned = after
        .trim()
        .trim_start_matches([':', '=', '-', '#', '/', ';', ','])
        .trim();
    if cleaned.is_empty() {
        return false;
    }
    cleaned
        .chars()
        .filter(|c| !c.is_ascii() && c.is_alphanumeric())
        .count()
        >= 6
        || cleaned
            .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-')))
            .filter(|w| is_substantive_word(w))
            .count()
            >= 3
}
