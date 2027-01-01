use std::collections::BTreeSet;
use std::ops::Range;

use tree_sitter::Node;

use crate::facts::context::FileCommentMap;
use crate::lang::{
    ATTRIBUTE_ANNOTATION_KINDS, LanguageFamily, decode_ast_string_literal, is_string_literal_kind,
    node_trimmed_text, rust_attribute_name_and_args,
};

use super::super::{GamingFinding, GamingKind, has_nearby_comment, push_gaming};
use super::{has_substantive_waiver_reason, strip_kw};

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

pub(in crate::facts::gaming) struct AstWaiverVisitor<'a> {
    source: &'a str,
    family: LanguageFamily,
    path: &'a str,
    comments: &'a FileCommentMap,
    inline_test_byte_ranges: &'a [Range<usize>],
    attr_lines: BTreeSet<usize>,
}

impl<'a> AstWaiverVisitor<'a> {
    pub(in crate::facts::gaming) fn new(
        path: &'a str,
        source: &'a str,
        family: LanguageFamily,
        comments: &'a FileCommentMap,
        inline_test_byte_ranges: &'a [Range<usize>],
    ) -> Self {
        Self {
            source,
            family,
            path,
            comments,
            inline_test_byte_ranges,
            attr_lines: BTreeSet::new(),
        }
    }

    pub(in crate::facts::gaming) fn visit_node(
        &mut self,
        node: Node<'_>,
        out: &mut Vec<GamingFinding>,
    ) {
        let kind = node.kind();
        if matches!(self.family, LanguageFamily::Rust | LanguageFamily::Java)
            && ATTRIBUTE_ANNOTATION_KINDS.contains(&kind)
        {
            self.attr_lines
                .extend((node.start_position().row + 1)..=(node.end_position().row + 1));
        }
        let msg = match self.family {
            LanguageFamily::Rust if matches!(kind, "attribute_item" | "inner_attribute_item") => {
                let in_test_attr = kind == "attribute_item"
                    && self
                        .inline_test_byte_ranges
                        .iter()
                        .any(|range| range.contains(&node.start_byte()));
                (!in_test_attr)
                    .then(|| {
                        check_rust_allow_attr(node, self.source, self.comments, &self.attr_lines)
                    })
                    .flatten()
            }
            LanguageFamily::Java if matches!(kind, "annotation" | "marker_annotation") => {
                check_suppress_warnings(node, self.source, self.comments, &self.attr_lines)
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
    let attr_name = node_trimmed_text(path_node, source)?;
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
