//! Declarative canonical language registry and per-family AST specifications.
//! Depends only on `ast`, `hooks`, `public_items`, and `rust_attrs` (strictly acyclic).

use tree_sitter::Node;

use super::ast::{
    self, ARROW_FUNCTION, CallableNode, DepGraphSpec, FUNCTION_DECLARATION, FUNCTION_DEFINITION,
    FUNCTION_ITEM, GENERATOR_FUNCTION_DECLARATION, METHOD_DECLARATION, METHOD_DEFINITION,
    NAME_FIELD, child_by_kind,
};
use super::hooks;
use super::public_items;
use super::rust_attrs::is_rust_inline_test_module;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(usize)]
pub(crate) enum LanguageFamily {
    Rust = 0,
    JavaScriptTypeScript = 1,
    Python = 2,
    Go = 3,
    Java = 4,
    CSharp = 5,
    Lean = 6,
}

impl LanguageFamily {
    pub(crate) fn spec(self) -> &'static LanguageSpec {
        &all_specs()[self as usize]
    }

    /// Wrap a bare statement snippet in a minimal valid compilation unit for
    /// languages that disallow top-level statements, returning `(wrapped, line_offset)`.
    pub(crate) fn wrap_snippet(self, snippet: &str) -> Option<(String, usize)> {
        match self {
            Self::Rust => Some((format!("fn __reforge_hunk__() {{\n{snippet}\n}}"), 1)),
            Self::Java | Self::CSharp => Some((
                format!("class __ReforgeHunk {{\nvoid __run() {{\n{snippet}\n}}\n}}"),
                2,
            )),
            Self::Go => Some((format!("package p\nfunc __run() {{\n{snippet}\n}}"), 2)),
            _ => None,
        }
    }

    /// Returns `true` when a non-JS/TS callable node is private (preserving the
    /// `name.starts_with('_')` fallback when Java/C# methods omit explicit modifiers).
    pub(crate) fn is_private_callable(self, node: Node<'_>, name: &str, source: &str) -> bool {
        let starts_upper = name.chars().next().is_some_and(char::is_uppercase);
        match self {
            Self::Rust => node.kind() == FUNCTION_ITEM && !starts_upper,
            Self::Go => {
                if node.kind() == FUNCTION_DECLARATION {
                    !starts_upper
                } else {
                    name.starts_with('_')
                }
            }
            Self::Java => {
                if child_by_kind(node, "modifiers").is_some() {
                    has_modifiers_private(node, source)
                } else {
                    name.starts_with('_')
                }
            }
            Self::CSharp => {
                if child_by_kind(node, "modifier").is_some() {
                    has_child_keyword(node, source, "modifier", "private")
                } else {
                    name.starts_with('_')
                }
            }
            _ => !starts_upper && name.starts_with('_'),
        }
    }
}

fn has_modifiers_private(node: Node<'_>, source: &str) -> bool {
    child_by_kind(node, "modifiers")
        .and_then(|modifiers| modifiers.utf8_text(source.as_bytes()).ok())
        .is_some_and(|text| text.split_whitespace().any(|token| token == "private"))
}

fn has_child_keyword(node: Node<'_>, source: &str, child_kind: &str, keyword: &str) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).any(|child| {
        child.kind() == child_kind
            && child
                .utf8_text(source.as_bytes())
                .ok()
                .is_some_and(|text| text.trim() == keyword)
    })
}

pub(crate) fn all_specs() -> &'static [LanguageSpec] {
    &FAMILY_SPECS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LanguageCapability {
    Parsed,
    Typed,
    DepGraph,
    AntiGaming,
    RedefinedName,
}

impl LanguageCapability {
    const fn bit(self) -> u16 {
        match self {
            Self::Parsed => 1 << 0,
            Self::Typed => 1 << 1,
            Self::DepGraph => 1 << 2,
            Self::AntiGaming => 1 << 3,
            Self::RedefinedName => 1 << 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LanguageCapabilities(u16);

impl LanguageCapabilities {
    pub(crate) const fn empty() -> Self {
        Self(0)
    }

    pub(crate) const fn with(self, capability: LanguageCapability) -> Self {
        Self(self.0 | capability.bit())
    }

    pub(crate) const fn contains(self, capability: LanguageCapability) -> bool {
        (self.0 & capability.bit()) != 0
    }
}

pub(super) const CAP_TYPED: LanguageCapabilities = LanguageCapabilities::empty()
    .with(LanguageCapability::Parsed)
    .with(LanguageCapability::Typed);

pub(super) const CAP_RUST: LanguageCapabilities = CAP_TYPED
    .with(LanguageCapability::DepGraph)
    .with(LanguageCapability::AntiGaming);

pub(super) const CAP_JS_TS: LanguageCapabilities = CAP_RUST;

pub(super) const CAP_PYTHON: LanguageCapabilities =
    CAP_JS_TS.with(LanguageCapability::RedefinedName);

pub(super) const CAP_GO: LanguageCapabilities = CAP_TYPED.with(LanguageCapability::AntiGaming);

pub(super) const CAP_JAVA: LanguageCapabilities = CAP_TYPED.with(LanguageCapability::AntiGaming);

pub(super) const CAP_CSHARP: LanguageCapabilities = CAP_TYPED
    .with(LanguageCapability::DepGraph)
    .with(LanguageCapability::AntiGaming);

pub(super) const CAP_LEAN: LanguageCapabilities = CAP_TYPED.with(LanguageCapability::DepGraph);

// ---------------------------------------------------------------------------
// Per-Family LanguageSpec
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub(crate) enum ParameterExtractor {
    FieldNamed,
    Rust,
    JsTs,
    Python,
    Go,
    Lean,
}

#[derive(Clone, Copy)]
pub(crate) enum PublicItemStrategy {
    Rust,
    Java,
    Lean,
    Custom(fn(Node<'_>, &str) -> usize),
}

pub(crate) struct LanguageSpec {
    pub(crate) capabilities: LanguageCapabilities,
    pub(crate) dep_graph: Option<DepGraphSpec>,
    pub(crate) callable_kinds: &'static [&'static str],
    pub(crate) type_kinds: &'static [&'static str],
    pub(crate) type_alt_name_field: Option<(&'static str, &'static str)>,
    pub(crate) type_member_kinds: &'static [&'static str],
    pub(crate) import_kinds: &'static [&'static str],
    pub(crate) rust_public_extra_kinds: &'static [&'static str],
    pub(crate) logical_op_tokens: &'static [&'static str],
    pub(crate) interpolated_string_kind: Option<&'static str>,
    pub(crate) interpolation_child_kinds: &'static [&'static str],
    pub(crate) parameter_kinds: &'static [&'static str],
    extract_callable_fn: for<'tree, 'src> fn(
        Node<'tree>,
        &'src str,
        &'static [&'static str],
    ) -> Option<CallableNode<'tree>>,
    parameter_extractor: ParameterExtractor,
    custom_import_counter: Option<fn(Node<'_>, &str) -> usize>,
    public_item_strategy: PublicItemStrategy,
    pub(crate) is_inline_test_module: fn(Node<'_>, &str) -> bool,
}

impl LanguageSpec {
    pub(crate) fn extract_callable<'tree>(
        &'static self,
        node: Node<'tree>,
        source: &str,
    ) -> Option<CallableNode<'tree>> {
        (self.extract_callable_fn)(node, source, self.callable_kinds)
    }

    pub(crate) fn extract_type_name(&self, node: Node<'_>, source: &str) -> Option<String> {
        let kind = node.kind();
        if !self.type_kinds.contains(&kind) {
            return None;
        }
        let field = match self.type_alt_name_field {
            Some((alt_kind, alt_field)) if kind == alt_kind => alt_field,
            _ => NAME_FIELD,
        };
        node.child_by_field_name(field)?
            .utf8_text(source.as_bytes())
            .ok()
            .map(str::to_string)
    }

    pub(crate) fn extract_parameters(&self, parameters: Node<'_>, source: &str) -> Vec<String> {
        match self.parameter_extractor {
            ParameterExtractor::FieldNamed => {
                ast::field_named_parameter_names(parameters, source, self.parameter_kinds)
            }
            ParameterExtractor::Rust => ast::rust_parameter_names(parameters, source),
            ParameterExtractor::JsTs => {
                ast::js_ts_parameter_names(parameters, source, self.parameter_kinds)
            }
            ParameterExtractor::Python => {
                ast::python_parameter_names(parameters, source, self.parameter_kinds)
            }
            ParameterExtractor::Go => ast::go_parameter_names(parameters, source),
            ParameterExtractor::Lean => ast::lean_parameter_names(parameters, source),
        }
    }

    pub(crate) fn count_top_level_imports(&self, root: Node<'_>, source: &str) -> usize {
        if let Some(counter) = self.custom_import_counter {
            return counter(root, source);
        }
        if self.import_kinds.is_empty() {
            return 0;
        }
        let mut cursor = root.walk();
        root.children(&mut cursor)
            .filter(|child| self.import_kinds.contains(&child.kind()))
            .count()
    }

    pub(crate) fn count_public_items(
        &self,
        root: Node<'_>,
        source: &str,
        include_tests: bool,
    ) -> usize {
        match self.public_item_strategy {
            PublicItemStrategy::Rust => {
                let mut cursor = root.walk();
                root.named_children(&mut cursor)
                    .filter(|child| {
                        if !include_tests && (self.is_inline_test_module)(*child, source) {
                            return false;
                        }
                        let kind = child.kind();
                        let is_item = self.callable_kinds.contains(&kind)
                            || (self.type_kinds.contains(&kind) && kind != "impl_item")
                            || self.import_kinds.contains(&kind)
                            || self.rust_public_extra_kinds.contains(&kind);
                        is_item
                            && public_items::has_unrestricted_rust_pub_visibility(*child, source)
                    })
                    .count()
            }
            PublicItemStrategy::Java => public_items::count_java_public_items(
                root,
                source,
                self.type_kinds,
                self.type_member_kinds,
            ),
            PublicItemStrategy::Lean => public_items::count_lean_public_items(
                root,
                source,
                self.callable_kinds,
                self.type_kinds,
            ),
            PublicItemStrategy::Custom(counter) => counter(root, source),
        }
    }

    pub(crate) fn is_callable_or_type_kind(&self, kind: &str) -> bool {
        self.callable_kinds.contains(&kind) || self.type_kinds.contains(&kind)
    }

    pub(crate) fn is_logical_op(&self, token: &str) -> bool {
        self.logical_op_tokens.contains(&token)
    }

    /// Returns `true` when `node` represents an AST import statement, external
    /// module declaration (`mod foo;`), or JS/TS re-export.
    pub(crate) fn is_ast_import_node(&self, node: Node<'_>) -> bool {
        let kind = node.kind();
        if self.import_kinds.contains(&kind) || kind == "extern_crate_declaration" {
            return true;
        }
        if kind == "mod_item" {
            return node.child_by_field_name("body").is_none();
        }
        kind == "export_statement" && node.child_by_field_name("source").is_some()
    }

    /// Returns `true` when `node` is an interpolated string literal containing
    /// at least one interpolation child for this language family.
    pub(crate) fn has_interpolation_child(&self, node: Node<'_>) -> bool {
        if self.interpolation_child_kinds.is_empty() {
            return false;
        }
        if let Some(required_kind) = self.interpolated_string_kind
            && node.kind() != required_kind
        {
            return false;
        }
        self.subtree_has_interpolation_child(node)
    }

    fn subtree_has_interpolation_child(&self, node: Node<'_>) -> bool {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if self.interpolation_child_kinds.contains(&child.kind())
                || self.subtree_has_interpolation_child(child)
            {
                return true;
            }
        }
        false
    }

    pub(crate) fn is_inside_inline_test_module(&self, node: Node<'_>, source: &str) -> bool {
        let mut current = Some(node);
        while let Some(candidate) = current {
            if (self.is_inline_test_module)(candidate, source) {
                return true;
            }
            current = candidate.parent();
        }
        false
    }
}

const STANDARD_LOGICAL_OPS: &[&str] = &["&&", "||"];
const WORD_LOGICAL_OPS: &[&str] = &["&&", "||", "and", "or"];
const LEAN_LOGICAL_OPS: &[&str] = &["&&", "||", "∧", "∨", "/\\", "\\/"];

/// Indexed directly by `LanguageFamily as usize`.
pub(crate) const FAMILY_SPECS: [LanguageSpec; 7] = [
    // 0: Rust
    LanguageSpec {
        capabilities: CAP_RUST,
        dep_graph: Some(hooks::RUST_DEP_GRAPH),
        callable_kinds: &[FUNCTION_ITEM],
        type_kinds: &["struct_item", "enum_item", "trait_item", "impl_item"],
        type_alt_name_field: Some(("impl_item", "type")),
        type_member_kinds: &[
            "field_declaration",
            FUNCTION_ITEM,
            "associated_type",
            "const_item",
        ],
        import_kinds: &["use_declaration"],
        rust_public_extra_kinds: &["type_item", "const_item", "static_item", "mod_item"],
        logical_op_tokens: STANDARD_LOGICAL_OPS,
        interpolated_string_kind: None,
        interpolation_child_kinds: &[],
        parameter_kinds: &["parameter"],
        extract_callable_fn: |n, s, _| ast::extract_rust_callable(n, s),
        parameter_extractor: ParameterExtractor::Rust,
        custom_import_counter: None,
        public_item_strategy: PublicItemStrategy::Rust,
        is_inline_test_module: is_rust_inline_test_module,
    },
    // 1: JavaScriptTypeScript
    LanguageSpec {
        capabilities: CAP_JS_TS,
        dep_graph: Some(hooks::JS_TS_DEP_GRAPH),
        callable_kinds: &[
            FUNCTION_DECLARATION,
            GENERATOR_FUNCTION_DECLARATION,
            METHOD_DEFINITION,
            ARROW_FUNCTION,
            "function_expression",
        ],
        type_kinds: &[
            "class_declaration",
            "interface_declaration",
            "type_alias_declaration",
        ],
        type_alt_name_field: None,
        type_member_kinds: &[
            METHOD_DEFINITION,
            "public_field_definition",
            "field_definition",
            "property_signature",
            "method_signature",
        ],
        import_kinds: &["import_statement"],
        rust_public_extra_kinds: &[],
        logical_op_tokens: STANDARD_LOGICAL_OPS,
        interpolated_string_kind: Some("template_string"),
        interpolation_child_kinds: &["template_substitution"],
        parameter_kinds: &[
            "required_parameter",
            "optional_parameter",
            "assignment_pattern",
            "rest_pattern",
            "object_pattern",
            "array_pattern",
        ],
        extract_callable_fn: |n, s, _| ast::extract_js_ts_callable(n, s),
        parameter_extractor: ParameterExtractor::JsTs,
        custom_import_counter: Some(ast::count_js_ts_imports),
        public_item_strategy: PublicItemStrategy::Custom(public_items::count_js_ts_public_items),
        is_inline_test_module: ast::never_inline_test_module,
    },
    // 2: Python
    LanguageSpec {
        capabilities: CAP_PYTHON,
        dep_graph: Some(hooks::PYTHON_DEP_GRAPH),
        callable_kinds: &[FUNCTION_DEFINITION],
        type_kinds: &["class_definition"],
        type_alt_name_field: None,
        type_member_kinds: &[FUNCTION_DEFINITION, "assignment"],
        import_kinds: &["import_statement", "import_from_statement"],
        rust_public_extra_kinds: &[],
        logical_op_tokens: WORD_LOGICAL_OPS,
        interpolated_string_kind: None,
        interpolation_child_kinds: &["interpolation"],
        parameter_kinds: &[
            "default_parameter",
            "typed_parameter",
            "typed_default_parameter",
            "list_splat",
            "list_splat_pattern",
            "dictionary_splat",
            "dictionary_splat_pattern",
        ],
        extract_callable_fn: |n, s, _| ast::extract_python_callable(n, s),
        parameter_extractor: ParameterExtractor::Python,
        custom_import_counter: None,
        public_item_strategy: PublicItemStrategy::Custom(public_items::count_python_public_items),
        is_inline_test_module: ast::never_inline_test_module,
    },
    // 3: Go
    LanguageSpec {
        capabilities: CAP_GO,
        dep_graph: None,
        callable_kinds: &[FUNCTION_DECLARATION, METHOD_DECLARATION],
        type_kinds: &["type_spec"],
        type_alt_name_field: None,
        type_member_kinds: &["field_declaration", "method_elem"],
        import_kinds: &["import_declaration"],
        rust_public_extra_kinds: &[],
        logical_op_tokens: STANDARD_LOGICAL_OPS,
        interpolated_string_kind: None,
        interpolation_child_kinds: &[],
        parameter_kinds: &["parameter_declaration"],
        extract_callable_fn: |n, s, _| ast::extract_go_callable(n, s),
        parameter_extractor: ParameterExtractor::Go,
        custom_import_counter: Some(ast::count_go_imports),
        public_item_strategy: PublicItemStrategy::Custom(public_items::count_go_public_items),
        is_inline_test_module: ast::never_inline_test_module,
    },
    // 4: Java
    LanguageSpec {
        capabilities: CAP_JAVA,
        dep_graph: None,
        callable_kinds: &[
            METHOD_DECLARATION,
            "constructor_declaration",
            "compact_constructor_declaration",
        ],
        type_kinds: &[
            "class_declaration",
            "interface_declaration",
            "enum_declaration",
            "record_declaration",
            "annotation_type_declaration",
        ],
        type_alt_name_field: None,
        type_member_kinds: &[
            METHOD_DECLARATION,
            "constructor_declaration",
            "compact_constructor_declaration",
            "field_declaration",
        ],
        import_kinds: &["import_declaration"],
        rust_public_extra_kinds: &[],
        logical_op_tokens: STANDARD_LOGICAL_OPS,
        interpolated_string_kind: None,
        interpolation_child_kinds: &[],
        parameter_kinds: &["formal_parameter", "spread_parameter"],
        extract_callable_fn: |n, s, _| ast::extract_java_callable(n, s),
        parameter_extractor: ParameterExtractor::FieldNamed,
        custom_import_counter: None,
        public_item_strategy: PublicItemStrategy::Java,
        is_inline_test_module: ast::never_inline_test_module,
    },
    // 5: CSharp
    LanguageSpec {
        capabilities: CAP_CSHARP,
        dep_graph: Some(hooks::CSHARP_DEP_GRAPH),
        callable_kinds: &[
            METHOD_DECLARATION,
            "constructor_declaration",
            "local_function_statement",
        ],
        type_kinds: &[
            "class_declaration",
            "interface_declaration",
            "struct_declaration",
            "record_declaration",
            "enum_declaration",
        ],
        type_alt_name_field: None,
        type_member_kinds: &[
            METHOD_DECLARATION,
            "constructor_declaration",
            "field_declaration",
            "property_declaration",
        ],
        import_kinds: &["using_directive"],
        rust_public_extra_kinds: &[],
        logical_op_tokens: STANDARD_LOGICAL_OPS,
        interpolated_string_kind: None,
        interpolation_child_kinds: &["interpolation"],
        parameter_kinds: &["parameter"],
        extract_callable_fn: |n, s, _| ast::extract_csharp_callable(n, s),
        parameter_extractor: ParameterExtractor::FieldNamed,
        custom_import_counter: None,
        public_item_strategy: PublicItemStrategy::Custom(public_items::count_csharp_public_items),
        is_inline_test_module: ast::never_inline_test_module,
    },
    // 6: Lean
    LanguageSpec {
        capabilities: CAP_LEAN,
        dep_graph: Some(hooks::LEAN_DEP_GRAPH),
        callable_kinds: &[
            "def",
            "theorem",
            "abbrev",
            "opaque",
            "instance",
            "where_aux_def",
        ],
        type_kinds: &["structure", "inductive"],
        type_alt_name_field: None,
        type_member_kinds: &["field", "ctor_alt"],
        import_kinds: &["import", "import_cmd"],
        rust_public_extra_kinds: &[],
        logical_op_tokens: LEAN_LOGICAL_OPS,
        interpolated_string_kind: Some("interpolated_str"),
        interpolation_child_kinds: &["interpolation"],
        parameter_kinds: &[
            "explicit_binder",
            "implicit_binder",
            "strict_implicit_binder",
            "instance_binder",
        ],
        extract_callable_fn: ast::extract_lean_callable,
        parameter_extractor: ParameterExtractor::Lean,
        custom_import_counter: None,
        public_item_strategy: PublicItemStrategy::Lean,
        is_inline_test_module: ast::never_inline_test_module,
    },
];
