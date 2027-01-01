//! Per-language parameter name extraction hooks wired into `LanguageSpec`.
//! Depends only on `ast` (strictly acyclic).

use tree_sitter::Node;

use super::{
    FIELD_IDENTIFIER_KIND, IDENTIFIER_KIND, NAME_FIELD, SHORTHAND_PROPERTY_IDENTIFIER_KIND,
    is_binding_identifier_kind, normalize_identifier,
};

fn normalized_ident_text(node: Node<'_>, source: &str) -> Option<String> {
    node.utf8_text(source.as_bytes())
        .ok()
        .map(normalize_identifier)
        .filter(|name| !name.is_empty())
}

fn first_js_ts_binding_name(node: Node<'_>, source: &str) -> Option<String> {
    let kind = node.kind();
    if matches!(kind, "type_annotation" | "return_type") {
        return None;
    }
    if is_binding_identifier_kind(kind) {
        return normalized_ident_text(node, source);
    }
    if let Some(binding_child) = node
        .child_by_field_name("pattern")
        .or_else(|| node.child_by_field_name("left"))
        .or_else(|| node.child_by_field_name("argument"))
        .or_else(|| node.child_by_field_name(NAME_FIELD))
    {
        return first_js_ts_binding_name(binding_child, source);
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find_map(|child| first_js_ts_binding_name(child, source))
}

struct ParamCollector<'a> {
    source: &'a str,
    names: Vec<String>,
}

impl<'a> ParamCollector<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            names: Vec::new(),
        }
    }

    fn collect_name(&mut self, node: Node<'_>) {
        match node.kind() {
            IDENTIFIER_KIND
            | FIELD_IDENTIFIER_KIND
            | SHORTHAND_PROPERTY_IDENTIFIER_KIND
            | "shorthand_field_identifier" => {
                if let Some(name) = normalized_ident_text(node, self.source)
                    && name != "self"
                {
                    self.names.push(name);
                }
            }
            "type_identifier" | "primitive_type" | "attribute_item" => {}
            _ => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.collect_name(child);
                }
            }
        }
    }
}

const JS_TS_PARAM_FALLBACK_KINDS: &[&str] = &[
    "required_parameter",
    "optional_parameter",
    "assignment_pattern",
    "rest_pattern",
    "object_pattern",
    "array_pattern",
];

const PYTHON_PARAM_FALLBACK_KINDS: &[&str] = &[
    "default_parameter",
    "typed_parameter",
    "typed_default_parameter",
    "list_splat",
    "list_splat_pattern",
    "dictionary_splat",
    "dictionary_splat_pattern",
];

fn field_named_parameter_names(parameters: Node<'_>, source: &str, kinds: &[&str]) -> Vec<String> {
    let mut names = Vec::new();
    let mut cursor = parameters.walk();
    for child in parameters.named_children(&mut cursor) {
        if !kinds.contains(&child.kind()) {
            continue;
        }
        let name_node = child.child_by_field_name(NAME_FIELD).or_else(|| {
            super::child_by_kind(child, "variable_declarator")
                .and_then(|decl| decl.child_by_field_name(NAME_FIELD))
        });
        if let Some(name) = name_node.and_then(|name| normalized_ident_text(name, source)) {
            names.push(name);
        } else {
            names.push("value".to_string());
        }
    }
    names
}

pub(crate) fn java_parameter_names(parameters: Node<'_>, source: &str) -> Vec<String> {
    field_named_parameter_names(
        parameters,
        source,
        &["formal_parameter", "spread_parameter"],
    )
}

pub(crate) fn csharp_parameter_names(parameters: Node<'_>, source: &str) -> Vec<String> {
    field_named_parameter_names(parameters, source, &["parameter"])
}

pub(crate) fn rust_parameter_names(parameters: Node<'_>, source: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut cursor = parameters.walk();
    for child in parameters.named_children(&mut cursor) {
        if matches!(child.kind(), "self_parameter" | "attribute_item")
            || super::is_comment_node_kind(child.kind())
        {
            continue;
        }
        if matches!(child.kind(), "parameter" | "variadic_parameter") {
            let name = child
                .child_by_field_name("pattern")
                .and_then(|pattern| simple_rust_pattern_name(pattern, source))
                .unwrap_or_else(|| "_".to_string());
            names.push(name);
        }
    }
    names
}

fn simple_rust_pattern_name(pattern: Node<'_>, source: &str) -> Option<String> {
    match pattern.kind() {
        IDENTIFIER_KIND => normalized_ident_text(pattern, source),
        "mut_pattern" | "ref_pattern" => {
            let mut cursor = pattern.walk();
            pattern
                .named_children(&mut cursor)
                .find_map(|child| simple_rust_pattern_name(child, source))
        }
        _ => None,
    }
}

pub(crate) fn js_ts_parameter_names(parameters: Node<'_>, source: &str) -> Vec<String> {
    if is_binding_identifier_kind(parameters.kind()) {
        return first_js_ts_binding_name(parameters, source)
            .filter(|name| name != "this")
            .into_iter()
            .collect();
    }
    let mut names = Vec::new();
    let mut cursor = parameters.walk();
    for child in parameters.named_children(&mut cursor) {
        let name = first_js_ts_binding_name(child, source).or_else(|| {
            let kind = child.kind();
            (is_binding_identifier_kind(kind) || JS_TS_PARAM_FALLBACK_KINDS.contains(&kind))
                .then(|| "value".to_string())
        });
        if let Some(name) = name
            && name != "this"
        {
            names.push(name);
        }
    }
    names
}

pub(crate) fn python_parameter_names(params: Node<'_>, source: &str) -> Vec<String> {
    let mut collector = ParamCollector::new(source);
    let mut cursor = params.walk();
    for parameter in params.named_children(&mut cursor) {
        let before = collector.names.len();
        if parameter.kind() == IDENTIFIER_KIND {
            collector.collect_name(parameter);
        } else if let Some(name) = parameter.child_by_field_name(NAME_FIELD) {
            collector.collect_name(name);
        } else if matches!(
            parameter.kind(),
            "typed_parameter"
                | "list_splat_pattern"
                | "dictionary_splat_pattern"
                | "list_splat"
                | "dictionary_splat"
        ) {
            // In tree-sitter-python, `typed_parameter` and splat patterns have no `name` field;
            // their parameter identifier is the first `identifier` named child (not the `type` field).
            let mut inner = parameter.walk();
            for child in parameter.named_children(&mut inner) {
                if child.kind() == IDENTIFIER_KIND {
                    collector.collect_name(child);
                    break;
                }
                if matches!(
                    child.kind(),
                    "list_splat_pattern" | "dictionary_splat_pattern"
                ) && let Some(ident) = super::child_by_kind(child, IDENTIFIER_KIND)
                {
                    collector.collect_name(ident);
                    break;
                }
            }
        }
        if collector.names.len() == before
            && PYTHON_PARAM_FALLBACK_KINDS.contains(&parameter.kind())
        {
            collector.names.push("value".to_string());
        }
    }
    collector
        .names
        .retain(|name| name != "self" && name != "cls");
    collector.names
}

pub(crate) fn go_parameter_names(parameters: Node<'_>, source: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut cursor = parameters.walk();
    for child in parameters.named_children(&mut cursor) {
        if !matches!(
            child.kind(),
            "parameter_declaration" | "variadic_parameter_declaration"
        ) {
            continue;
        }
        let before_type = child
            .children_by_field_name(NAME_FIELD, &mut child.walk())
            .filter_map(|name| normalized_ident_text(name, source))
            .collect::<Vec<_>>();
        if before_type.is_empty() {
            names.push("value".to_string());
        } else {
            names.extend(before_type);
        }
    }
    names
}

pub(crate) fn lean_parameter_names(parameters: Node<'_>, source: &str) -> Vec<String> {
    let mut collector = ParamCollector::new(source);
    let mut cursor = parameters.walk();
    for binder in parameters.named_children(&mut cursor) {
        match binder.kind() {
            "explicit_binder" => {
                let mut binder_cursor = binder.walk();
                let mut found = false;
                for name in binder.children_by_field_name(NAME_FIELD, &mut binder_cursor) {
                    let before = collector.names.len();
                    collector.collect_name(name);
                    found |= collector.names.len() > before;
                }
                if !found {
                    collector.names.push("value".to_string());
                }
            }
            IDENTIFIER_KIND => collector.collect_name(binder),
            "tuple_binder" | "anon_ctor_binder" => {
                let before = collector.names.len();
                collector.collect_name(binder);
                if collector.names.len() == before {
                    collector.names.push("value".to_string());
                }
            }
            _ => {}
        }
    }
    collector.names
}
