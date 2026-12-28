use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::lang::{
    FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM, LanguageFamily, METHOD_DECLARATION,
    NAME_FIELD, child_by_kind, rust_attributes_before,
};
use crate::model::{DetectedEvidence, DetectedMeasurement, Rule};

use super::test_risk_assertions::inspect_test_body_ast;
use super::{FileSignals, Occurrence};

const NEGATIVE_INTENT_WORDS: &[&str] = &[
    "invalid",
    "missing",
    "empty",
    "zero",
    "negative",
    "unauthorized",
    "forbidden",
    "not_found",
    "error",
    "err",
    "fail",
    "fails",
    "failure",
    "reject",
    "rejects",
    "rejected",
    "throw",
    "throws",
    "panic",
    "panics",
    "duplicate",
    "overflow",
    "underflow",
    "timeout",
    "denied",
    "boundary",
    "edge",
    "malformed",
    "corrupt",
    "bad",
    "broken",
    "wrong",
    "disallowed",
    "forbid",
    "forbids",
    "prevent",
    "prevents",
    "refuse",
    "refuses",
    "skip",
    "skips",
    "ignore",
    "ignores",
    "without",
    "cannot",
    "cant",
    "cap",
    "caps",
    "null",
    "nil",
    "none",
    "absent",
    "unknown",
    "unrecognized",
    "stale",
    "expired",
    "revoked",
    "mismatch",
];

struct TestCaseNode<'tree> {
    occurrence: Occurrence,
    title: String,
    body: Option<Node<'tree>>,
    has_negative_attribute: bool,
}

pub(in crate::detectors::structure) fn collect_happy_path_test_risk(
    parsed: &ParsedSourceFile,
    signals: &mut FileSignals,
) {
    if matches!(
        parsed.family,
        LanguageFamily::Bash | LanguageFamily::PowerShell
    ) {
        return;
    }
    let source = parsed.file.source.as_ref();
    let mut cases = Vec::new();
    collect_ast_test_cases(
        parsed.tree.root_node(),
        &parsed.file.display_path,
        source,
        parsed.family,
        &mut cases,
    );
    if cases.len() < 3 {
        return;
    }

    let mut has_assertions = false;
    let mut has_negative_or_boundary = false;

    for case in &cases {
        if case.has_negative_attribute || title_has_negative_intent(&case.title) {
            has_negative_or_boundary = true;
        }
        if let Some(body) = case.body {
            let (body_assert, body_neg) = inspect_test_body_ast(body, source, parsed.family);
            has_assertions |= body_assert;
            has_negative_or_boundary |= body_neg;
        }
    }

    if has_assertions && !has_negative_or_boundary {
        let occurrences: Vec<Occurrence> = cases.into_iter().map(|case| case.occurrence).collect();
        let count = occurrences.len();
        signals.happy_path_test_files.push((count, occurrences));
    }
}

pub(in crate::detectors::structure) fn happy_path_test_detections(
    test_files: Vec<(usize, Vec<Occurrence>)>,
) -> Vec<DetectedEvidence> {
    test_files
        .into_iter()
        .filter_map(|(test_count, locations)| {
            let representative = locations.first()?;
            Some(crate::model::DetectedEvidence::from(
                DetectedEvidenceInput::new(
                    Rule::HappyPathOnlyTests,
                    representative.path.clone(),
                    Some(representative.line),
                    format!(
                        "test file has {test_count} cases but no negative, error, or boundary assertions were detected"
                    ),
                    vec![DetectedMeasurement::threshold(
                        crate::model::MetricId::GroupSize,
                        test_count,
                        3,
                        "test cases",
                    )],
                )
                .with_related_locations(locations)
                .with_group_subject(),
            ))
        })
        .collect()
}

fn collect_ast_test_cases<'tree>(
    node: Node<'tree>,
    display_path: &str,
    source: &str,
    family: LanguageFamily,
    out: &mut Vec<TestCaseNode<'tree>>,
) {
    if let Some(case) = extract_test_case_node(node, display_path, source, family) {
        out.push(case);
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_ast_test_cases(child, display_path, source, family, out);
    }
}

fn extract_test_case_node<'tree>(
    node: Node<'tree>,
    display_path: &str,
    source: &str,
    family: LanguageFamily,
) -> Option<TestCaseNode<'tree>> {
    match family {
        LanguageFamily::Rust if node.kind() == FUNCTION_ITEM => {
            let attrs = rust_attributes_before(node, source);
            let is_test = attrs.iter().any(|attr| {
                let compact: String = attr.chars().filter(|ch| !ch.is_whitespace()).collect();
                compact == "#[test]"
                    || compact.starts_with("#[tokio::test")
                    || compact.starts_with("#[async_std::test")
                    || compact.starts_with("#[rstest")
                    || compact.starts_with("#[actix_rt::test")
            });
            if !is_test {
                return None;
            }
            let has_negative_attribute = attrs.iter().any(|attr| attr.contains("should_panic"));
            let name = node
                .child_by_field_name(NAME_FIELD)
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
                .unwrap_or("test")
                .to_string();
            Some(TestCaseNode {
                occurrence: Occurrence {
                    path: display_path.to_string(),
                    line: node.start_position().row + 1,
                    name: Some(name.clone()),
                    entity_key: None,
                },
                title: name,
                body: node.child_by_field_name("body"),
                has_negative_attribute,
            })
        }
        LanguageFamily::JavaScriptTypeScript if node.kind() == "call_expression" => {
            let callee = node
                .child_by_field_name("function")?
                .utf8_text(source.as_bytes())
                .ok()?
                .trim();
            if !matches!(
                callee,
                "test" | "it" | "test.only" | "it.only" | "test.concurrent" | "it.concurrent"
            ) && !callee.starts_with("test.each")
                && !callee.starts_with("it.each")
            {
                return None;
            }
            let args = node.child_by_field_name("arguments")?;
            let title = first_string_arg(args, source).unwrap_or_default();
            let body = find_js_callback_body(args);
            Some(TestCaseNode {
                occurrence: Occurrence {
                    path: display_path.to_string(),
                    line: node.start_position().row + 1,
                    name: (!title.is_empty()).then(|| title.clone()),
                    entity_key: None,
                },
                title,
                body,
                has_negative_attribute: false,
            })
        }
        LanguageFamily::Python if node.kind() == FUNCTION_DEFINITION => {
            let name = node
                .child_by_field_name(NAME_FIELD)?
                .utf8_text(source.as_bytes())
                .ok()?
                .to_string();
            if !name.starts_with("test_") {
                return None;
            }
            let has_negative_attribute = node
                .parent()
                .filter(|parent| parent.kind() == "decorated_definition")
                .and_then(|parent| parent.utf8_text(source.as_bytes()).ok())
                .is_some_and(|text| text.contains("xfail") || text.contains("raises"));
            Some(TestCaseNode {
                occurrence: Occurrence {
                    path: display_path.to_string(),
                    line: node.start_position().row + 1,
                    name: Some(name.clone()),
                    entity_key: None,
                },
                title: name,
                body: node.child_by_field_name("body"),
                has_negative_attribute,
            })
        }
        LanguageFamily::Go if node.kind() == FUNCTION_DECLARATION => {
            let name = node
                .child_by_field_name(NAME_FIELD)?
                .utf8_text(source.as_bytes())
                .ok()?
                .to_string();
            if !name.starts_with("Test") {
                return None;
            }
            Some(TestCaseNode {
                occurrence: Occurrence {
                    path: display_path.to_string(),
                    line: node.start_position().row + 1,
                    name: Some(name.clone()),
                    entity_key: None,
                },
                title: name,
                body: node.child_by_field_name("body"),
                has_negative_attribute: false,
            })
        }
        LanguageFamily::Java | LanguageFamily::CSharp | LanguageFamily::Kotlin
            if matches!(node.kind(), METHOD_DECLARATION | FUNCTION_DECLARATION) =>
        {
            let text = node.utf8_text(source.as_bytes()).ok()?;
            let header = text.split('{').next().unwrap_or(text);
            let is_test = header.contains("@Test")
                || header.contains("[Test")
                || header.contains("[Fact")
                || header.contains("[Theory");
            if !is_test {
                return None;
            }
            let has_negative_attribute =
                header.contains("expected") || header.contains("ExpectedException");
            let name = node
                .child_by_field_name(NAME_FIELD)
                .or_else(|| child_by_kind(node, "simple_identifier"))
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
                .unwrap_or("test")
                .to_string();
            let body = node
                .child_by_field_name("body")
                .or_else(|| child_by_kind(node, "function_body"));
            Some(TestCaseNode {
                occurrence: Occurrence {
                    path: display_path.to_string(),
                    line: node.start_position().row + 1,
                    name: Some(name.clone()),
                    entity_key: None,
                },
                title: name,
                body,
                has_negative_attribute,
            })
        }
        LanguageFamily::Php if matches!(node.kind(), METHOD_DECLARATION | FUNCTION_DEFINITION) => {
            let name = node
                .child_by_field_name(NAME_FIELD)?
                .utf8_text(source.as_bytes())
                .ok()?
                .to_string();
            if !name.starts_with("test") {
                return None;
            }
            Some(TestCaseNode {
                occurrence: Occurrence {
                    path: display_path.to_string(),
                    line: node.start_position().row + 1,
                    name: Some(name.clone()),
                    entity_key: None,
                },
                title: name,
                body: node.child_by_field_name("body"),
                has_negative_attribute: false,
            })
        }
        LanguageFamily::Ruby => {
            if node.kind() == "method" {
                let name = node
                    .child_by_field_name(NAME_FIELD)?
                    .utf8_text(source.as_bytes())
                    .ok()?
                    .to_string();
                if !name.starts_with("test_") {
                    return None;
                }
                return Some(TestCaseNode {
                    occurrence: Occurrence {
                        path: display_path.to_string(),
                        line: node.start_position().row + 1,
                        name: Some(name.clone()),
                        entity_key: None,
                    },
                    title: name,
                    body: node.child_by_field_name("body"),
                    has_negative_attribute: false,
                });
            }
            if node.kind() == "call"
                && node
                    .child_by_field_name("method")
                    .and_then(|m| m.utf8_text(source.as_bytes()).ok())
                    == Some("it")
                && let Some(block) = node.child_by_field_name("block")
            {
                let title = node
                    .child_by_field_name("arguments")
                    .and_then(|args| first_string_arg(args, source))
                    .unwrap_or_default();
                return Some(TestCaseNode {
                    occurrence: Occurrence {
                        path: display_path.to_string(),
                        line: node.start_position().row + 1,
                        name: (!title.is_empty()).then(|| title.clone()),
                        entity_key: None,
                    },
                    title,
                    body: Some(block),
                    has_negative_attribute: false,
                });
            }
            None
        }
        _ => None,
    }
}

fn first_string_arg(args: Node<'_>, source: &str) -> Option<String> {
    let mut cursor = args.walk();
    for child in args.named_children(&mut cursor) {
        if child.kind().contains("string")
            && let Ok(text) = child.utf8_text(source.as_bytes())
        {
            return Some(text.trim_matches(['"', '\'', '`']).to_string());
        }
    }
    None
}

fn find_js_callback_body(args: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = args.walk();
    for child in args.named_children(&mut cursor) {
        if matches!(child.kind(), "arrow_function" | "function_expression") {
            return child.child_by_field_name("body");
        }
    }
    None
}

fn title_has_negative_intent(title: &str) -> bool {
    let lowered = title.to_ascii_lowercase();
    if lowered.contains("does not")
        || lowered.contains("doesn't")
        || lowered.contains("not found")
        || lowered.contains("does_not")
    {
        return true;
    }
    split_title_words(title)
        .iter()
        .any(|word| NEGATIVE_INTENT_WORDS.contains(&word.as_str()))
}

fn split_title_words(title: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() && !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            current.push(ch.to_ascii_lowercase());
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}
