use tree_sitter::Node;

use crate::index::ParsedSourceFile;
use crate::lang::lean::{
    is_lean_callable_kind, is_lean_type_kind, lean_callable_body, lean_callable_name,
};
use crate::lang::{
    ARROW_FUNCTION, BODY_FIELD, FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM,
    GENERATOR_FUNCTION_DECLARATION, IDENTIFIER_KIND, LanguageFamily, METHOD_DECLARATION,
    METHOD_DEFINITION, NAME_FIELD, child_by_kind,
};
use crate::model::{FunctionRawMetric, TypeRawMetric};

const CLASS_DECLARATION: &str = "class_declaration";
const INTERFACE_DECLARATION: &str = "interface_declaration";
const ENUM_DECLARATION: &str = "enum_declaration";

pub(super) fn extract_lightweight_outline(
    parsed: &ParsedSourceFile,
    is_test: bool,
    include_types: bool,
) -> (Vec<FunctionRawMetric>, Vec<TypeRawMetric>) {
    let mut collector = OutlineCollector {
        family: parsed.family,
        path: &parsed.file.display_path,
        source: &parsed.file.source,
        is_test,
        include_types,
        functions: Vec::new(),
        types: Vec::new(),
    };
    collector.visit(parsed.tree.root_node());
    (collector.functions, collector.types)
}

struct OutlineCollector<'a> {
    family: LanguageFamily,
    path: &'a str,
    source: &'a str,
    is_test: bool,
    include_types: bool,
    functions: Vec<FunctionRawMetric>,
    types: Vec<TypeRawMetric>,
}

impl OutlineCollector<'_> {
    fn visit(&mut self, node: Node<'_>) {
        if let Some(name) = self.outline_function_name(node) {
            let start = node.start_position().row;
            let end = node.end_position().row;
            self.functions.push(FunctionRawMetric {
                path: self.path.to_string(),
                name,
                line: start + 1,
                loc: end.saturating_sub(start) + 1,
                complexity: 0,
                nesting_depth: 0,
                parameter_count: 0,
                is_test: self.is_test,
            });
        }
        if self.include_types
            && let Some(name) = self.outline_type_name(node)
        {
            let start = node.start_position().row;
            let end = node.end_position().row;
            self.types.push(TypeRawMetric {
                path: self.path.to_string(),
                name,
                line: start + 1,
                loc: end.saturating_sub(start) + 1,
                member_count: 0,
                is_test: self.is_test,
            });
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.visit(child);
        }
    }

    fn outline_function_name(&self, node: Node<'_>) -> Option<String> {
        let kind = node.kind();
        match self.family {
            LanguageFamily::JavaScriptTypeScript
                if matches!(
                    kind,
                    FUNCTION_DECLARATION
                        | GENERATOR_FUNCTION_DECLARATION
                        | METHOD_DEFINITION
                        | ARROW_FUNCTION
                        | "function_expression"
                ) =>
            {
                js_ts_function_name(node, self.source)
            }
            LanguageFamily::Kotlin if kind == FUNCTION_DECLARATION => {
                child_by_kind(node, "function_body")?;
                node.child_by_field_name(NAME_FIELD)?
                    .utf8_text(self.source.as_bytes())
                    .ok()
                    .map(str::to_string)
            }
            LanguageFamily::PowerShell if kind == "function_statement" => {
                child_by_kind(node, "script_block")?;
                child_by_kind(node, "function_name")?
                    .utf8_text(self.source.as_bytes())
                    .ok()
                    .map(str::to_string)
            }
            LanguageFamily::Lean if is_lean_callable_kind(kind) => {
                lean_callable_body(node)?;
                lean_callable_name(node, self.source)
            }
            _ if is_standard_function_node(self.family, kind) => {
                node.child_by_field_name(BODY_FIELD)?;
                node.child_by_field_name(NAME_FIELD)?
                    .utf8_text(self.source.as_bytes())
                    .ok()
                    .map(str::to_string)
            }
            _ => None,
        }
    }

    fn outline_type_name(&self, node: Node<'_>) -> Option<String> {
        let kind = node.kind();
        let is_type = match self.family {
            LanguageFamily::Rust => {
                matches!(
                    kind,
                    "struct_item" | "enum_item" | "trait_item" | "impl_item"
                )
            }
            LanguageFamily::JavaScriptTypeScript => matches!(
                kind,
                CLASS_DECLARATION | INTERFACE_DECLARATION | "type_alias_declaration"
            ),
            LanguageFamily::Python => kind == "class_definition",
            LanguageFamily::Go => kind == "type_spec",
            LanguageFamily::Java => matches!(
                kind,
                CLASS_DECLARATION
                    | INTERFACE_DECLARATION
                    | ENUM_DECLARATION
                    | "annotation_type_declaration"
            ),
            LanguageFamily::CSharp => matches!(
                kind,
                CLASS_DECLARATION
                    | INTERFACE_DECLARATION
                    | "struct_declaration"
                    | "record_declaration"
                    | ENUM_DECLARATION
            ),
            LanguageFamily::Kotlin => matches!(kind, CLASS_DECLARATION | "object_declaration"),
            LanguageFamily::Lean => is_lean_type_kind(kind),
            LanguageFamily::Php => matches!(
                kind,
                CLASS_DECLARATION | INTERFACE_DECLARATION | "trait_declaration" | ENUM_DECLARATION
            ),
            LanguageFamily::Ruby => matches!(kind, "class" | "module"),
            LanguageFamily::Bash | LanguageFamily::PowerShell => false,
        };
        let name_node = match self.family {
            LanguageFamily::Rust if kind == "impl_item" => node.child_by_field_name("type"),
            _ if is_type => node.child_by_field_name(NAME_FIELD),
            _ => None,
        }?;
        name_node
            .utf8_text(self.source.as_bytes())
            .ok()
            .map(str::to_string)
    }
}

fn js_ts_function_name(node: Node<'_>, source: &str) -> Option<String> {
    node.child_by_field_name(BODY_FIELD)?;
    let explicit = node
        .child_by_field_name(NAME_FIELD)
        .and_then(|n| n.utf8_text(source.as_bytes()).ok())
        .map(str::to_string);
    let binding = node
        .parent()
        .filter(|parent| parent.kind() == "variable_declarator")
        .and_then(|decl| {
            (decl.child_by_field_name("value")?.id() == node.id()).then(|| {
                let name = decl.child_by_field_name(NAME_FIELD)?;
                (name.kind() == IDENTIFIER_KIND)
                    .then(|| name.utf8_text(source.as_bytes()).ok().map(str::to_string))
                    .flatten()
            })?
        });
    Some(explicit.or(binding).unwrap_or_else(|| "<anonymous>".into()))
}

fn is_standard_function_node(family: LanguageFamily, kind: &str) -> bool {
    matches!(
        (family, kind),
        (LanguageFamily::Rust, FUNCTION_ITEM)
            | (
                LanguageFamily::Python | LanguageFamily::Bash,
                FUNCTION_DEFINITION
            )
            | (
                LanguageFamily::Go,
                FUNCTION_DECLARATION | METHOD_DECLARATION
            )
            | (LanguageFamily::Java, METHOD_DECLARATION)
            | (
                LanguageFamily::CSharp,
                METHOD_DECLARATION | "constructor_declaration" | "local_function_statement"
            )
            | (
                LanguageFamily::Php,
                FUNCTION_DEFINITION | METHOD_DECLARATION
            )
            | (LanguageFamily::Ruby, "method" | "singleton_method")
    )
}
