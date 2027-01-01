use std::collections::{BTreeMap, VecDeque};

use tree_sitter::Node;

use crate::evidence_analysis::DetectedEvidenceInput;
use crate::index::ParsedSourceFile;
#[cfg(test)]
use crate::index::{SourceFile, parse_source_files};
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, RelatedLocation, Rule};

/// Only direct lexical children are compared. Conditional definitions and
/// decorated names are deliberately excluded: their binding semantics differ.
pub(super) fn scan(file: &ParsedSourceFile, detections: &mut Vec<DetectedEvidence>) {
    let mut scopes = VecDeque::from([(file.tree.root_node(), Vec::<String>::new())]);
    while let Some((scope, scope_path)) = scopes.pop_front() {
        let definitions = scope_definitions(scope, &scope_path, &file.file.source, &mut scopes);
        let scope_label = (!scope_path.is_empty()).then(|| scope_path.join("."));
        for (name, lines) in definitions {
            if lines.len() < 2 {
                continue;
            }
            let (qualified_name, message) = match &scope_label {
                Some(label) => (
                    format!("{label}.{name}"),
                    format!(
                        "name `{name}` is defined {} times in direct Python scope `{label}`; review whether later bindings intentionally replace earlier definitions",
                        lines.len()
                    ),
                ),
                None => (
                    name.to_string(),
                    format!(
                        "name `{name}` is defined {} times in the same direct Python scope; review whether later bindings intentionally replace earlier definitions",
                        lines.len()
                    ),
                ),
            };
            detections.push(
                DetectedEvidenceInput::group(
                    Rule::RedefinedName,
                    &file.file.display_path,
                    Some(lines[0]),
                    message,
                    vec![DetectedMeasurement::measurement(
                        MetricId::GroupSize,
                        lines.len(),
                        "definitions",
                    )],
                )
                .with_related_locations(
                    lines
                        .into_iter()
                        .enumerate()
                        .map(|(ord, line)| RelatedLocation {
                            path: file.file.display_path.clone(),
                            line,
                            name: Some(qualified_name.clone()),
                            entity_key: Some(format!(
                                "redefined_name:{}:{qualified_name}#{}",
                                file.file.display_path,
                                ord + 1
                            )),
                        })
                        .collect(),
                )
                .into(),
            );
        }
    }
}

fn scope_definitions<'tree, 'source>(
    scope: Node<'tree>,
    scope_path: &[String],
    source: &'source str,
    scopes: &mut VecDeque<(Node<'tree>, Vec<String>)>,
) -> BTreeMap<&'source str, Vec<usize>> {
    let mut definitions: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut cursor = scope.walk();
    for child in scope.named_children(&mut cursor) {
        let is_decorated = child.kind() == "decorated_definition";
        let definition = if is_decorated {
            child.child_by_field_name("definition")
        } else {
            Some(child)
        };
        let Some(definition) = definition
            .filter(|node| matches!(node.kind(), "function_definition" | "class_definition"))
        else {
            enqueue_nested_definition_bodies(child, scope_path, source, scopes);
            continue;
        };
        let name = definition
            .child_by_field_name("name")
            .and_then(|node| node.utf8_text(source.as_bytes()).ok());
        if let Some(body) = definition.child_by_field_name("body") {
            scopes.push_back((body, extend_scope_path(scope_path, name)));
        }
        let Some(name) = name else {
            continue;
        };
        if !is_decorated {
            definitions
                .entry(name)
                .or_default()
                .push(definition.start_position().row + 1);
        }
    }
    definitions
}

fn extend_scope_path(parent: &[String], name: Option<&str>) -> Vec<String> {
    let mut next = parent.to_vec();
    if let Some(name) = name.filter(|name| !name.is_empty()) {
        next.push(name.to_string());
    }
    next
}

fn enqueue_nested_definition_bodies<'tree>(
    node: Node<'tree>,
    scope_path: &[String],
    source: &str,
    scopes: &mut VecDeque<(Node<'tree>, Vec<String>)>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let definition = if matches!(child.kind(), "function_definition" | "class_definition") {
            Some(child)
        } else if child.kind() == "decorated_definition" {
            child
                .child_by_field_name("definition")
                .filter(|def| matches!(def.kind(), "function_definition" | "class_definition"))
        } else {
            None
        };
        if let Some(def) = definition {
            if let Some(body) = def.child_by_field_name("body") {
                let name = def
                    .child_by_field_name("name")
                    .and_then(|n| n.utf8_text(source.as_bytes()).ok());
                scopes.push_back((body, extend_scope_path(scope_path, name)));
            }
            continue;
        }
        enqueue_nested_definition_bodies(child, scope_path, source, scopes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(source: &str) -> Vec<DetectedEvidence> {
        let files = parse_source_files(&[SourceFile {
            path: "sample.py".into(),
            display_path: "sample.py".into(),
            source: source.into(),
        }])
        .unwrap();
        let mut detections = Vec::new();
        scan(&files[0], &mut detections);
        detections
    }

    #[test]
    fn reports_definitions_with_both_locations_in_each_direct_scope() {
        let findings = detect(
            "def check(): pass\nasync def check(): pass\nclass A:\n def run(self): pass\n def run(self): pass\ndef outer():\n def inner(): pass\n class inner: pass\n",
        );
        assert_eq!(findings.len(), 3);
        assert_eq!(
            findings[0]
                .related_locations
                .iter()
                .map(|l| l.line)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(
            findings
                .iter()
                .all(|f| f.kind == Rule::RedefinedName && f.related_locations.len() == 2)
        );
    }

    #[test]
    fn ignores_distinct_scopes_decorators_and_conditional_alternatives() {
        assert!(detect("class A:\n def run(self): pass\nclass B:\n def run(self): pass\nif flag:\n def check(): pass\nelse:\n def check(): pass\n@overload\ndef parse(x): ...\n@overload\ndef parse(x, y): ...\ndef parse(*args): pass\nclass C:\n @property\n def value(self): pass\n @value.setter\n def value(self, x): pass\n").is_empty());
    }

    #[test]
    fn decorated_definition_does_not_hide_plain_redefinitions() {
        let findings =
            detect("@registered\ndef check(): pass\ndef check(): pass\ndef check(): pass\n");
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0]
                .related_locations
                .iter()
                .map(|location| location.line)
                .collect::<Vec<_>>(),
            [3, 4]
        );
    }

    #[test]
    fn disambiguates_same_name_redefinitions_across_classes_with_scope_and_entity_key() {
        let findings = detect(
            "class Alpha:\n def run(self): pass\n def run(self): pass\nclass Beta:\n def run(self): pass\n def run(self): pass\n",
        );
        assert_eq!(findings.len(), 2);
        assert!(findings[0].message.contains("`Alpha`"), "{findings:#?}");
        assert!(findings[1].message.contains("`Beta`"), "{findings:#?}");
        assert_ne!(findings[0].message, findings[1].message);
        let keys_a: Vec<_> = findings[0]
            .related_locations
            .iter()
            .map(|loc| loc.entity_key.as_deref())
            .collect();
        let keys_b: Vec<_> = findings[1]
            .related_locations
            .iter()
            .map(|loc| loc.entity_key.as_deref())
            .collect();
        assert_eq!(
            keys_a,
            vec![
                Some("redefined_name:sample.py:Alpha.run#1"),
                Some("redefined_name:sample.py:Alpha.run#2")
            ]
        );
        assert_eq!(
            keys_b,
            vec![
                Some("redefined_name:sample.py:Beta.run#1"),
                Some("redefined_name:sample.py:Beta.run#2")
            ]
        );
    }
}
