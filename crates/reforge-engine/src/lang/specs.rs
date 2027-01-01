//! Declarative canonical language registry and per-family AST specifications.
//! Depends only on `ast`, `public_items`, and `rust_attrs` (strictly acyclic).

use tree_sitter::Node;

use super::ast::{
    self, ARROW_FUNCTION, CallableNode, DepGraphSpec, FUNCTION_DECLARATION, FUNCTION_DEFINITION,
    FUNCTION_ITEM, GENERATOR_FUNCTION_DECLARATION, METHOD_DECLARATION, METHOD_DEFINITION,
    NAME_FIELD, child_by_kind, has_modifier_token, is_comment_node_kind,
};
use super::public_items;
use super::rust_attrs::has_rust_inline_test_attribute;

const RUST_DEP_GRAPH: DepGraphSpec = DepGraphSpec {
    extensions: &["rs"],
    directory_index_file: Some("mod.rs"),
    supports_ts_nodenext: false,
};

const JS_TS_DEP_GRAPH: DepGraphSpec = DepGraphSpec {
    extensions: &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue"],
    directory_index_file: None,
    supports_ts_nodenext: true,
};

const PYTHON_DEP_GRAPH: DepGraphSpec = DepGraphSpec {
    extensions: &["py"],
    directory_index_file: Some("__init__.py"),
    supports_ts_nodenext: false,
};

const CSHARP_DEP_GRAPH: DepGraphSpec = DepGraphSpec {
    extensions: &["cs", "csx"],
    directory_index_file: None,
    supports_ts_nodenext: false,
};

const LEAN_DEP_GRAPH: DepGraphSpec = DepGraphSpec {
    extensions: &["lean"],
    directory_index_file: None,
    supports_ts_nodenext: false,
};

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

    /// Candidate compilation-unit wrappers for partial diff hunk snippets in languages
    /// that disallow top-level statements or bare methods, returning `(wrapped, line_offset)`.
    pub(crate) fn wrap_snippet_candidates(self, snippet: &str) -> Vec<(String, usize)> {
        match self {
            Self::Rust => vec![(format!("fn __reforge_hunk__() {{\n{snippet}\n}}"), 1)],
            Self::Java | Self::CSharp => vec![
                (format!("class __ReforgeHunk {{\n{snippet}\n}}"), 1),
                (
                    format!("class __ReforgeHunk {{\nvoid __run() {{\n{snippet}\n}}\n}}"),
                    2,
                ),
            ],
            Self::Go => vec![
                (format!("package p\n{snippet}"), 1),
                (format!("package p\nfunc __run() {{\n{snippet}\n}}"), 2),
            ],
            _ => Vec::new(),
        }
    }

    /// Returns `true` when a non-JS/TS callable node is private.
    pub(crate) fn is_private_callable(self, node: Node<'_>, name: &str, source: &str) -> bool {
        let starts_upper = name.chars().next().is_some_and(char::is_uppercase);
        match self {
            Self::Rust => {
                node.kind() == FUNCTION_ITEM
                    && matches!(
                        ast::rust_visibility(node, source),
                        None | Some(ast::RustVisibility::SelfOnly)
                    )
            }
            Self::Go => {
                if matches!(node.kind(), FUNCTION_DECLARATION | METHOD_DECLARATION) {
                    !starts_upper
                } else {
                    name.starts_with('_')
                }
            }
            Self::Java => java_callable_privacy(node, name, source),
            Self::CSharp => csharp_callable_privacy(node, source),
            Self::Lean => ast::lean_declaration_has_modifier(node, source, "private"),
            _ => !starts_upper && name.starts_with('_'),
        }
    }
}

fn java_callable_privacy(node: Node<'_>, name: &str, source: &str) -> bool {
    if has_modifier_token(node, source, &["public", "protected"]) {
        false
    } else if has_modifier_token(node, source, &["private"]) {
        true
    } else {
        name.starts_with('_')
    }
}

fn csharp_callable_privacy(node: Node<'_>, source: &str) -> bool {
    if has_modifier_token(node, source, &["public", "protected", "internal"]) {
        false
    } else if has_modifier_token(node, source, &["private"]) {
        true
    } else {
        // C# class/struct/record methods without an explicit access modifier are implicitly private.
        !(is_direct_member_of_csharp_interface(node)
            || child_by_kind(node, "explicit_interface_specifier").is_some())
    }
}

fn is_direct_member_of_csharp_interface(node: Node<'_>) -> bool {
    node.parent()
        .filter(|parent| parent.kind() == "declaration_list")
        .and_then(|parent| parent.parent())
        .is_some_and(|parent| parent.kind() == "interface_declaration")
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
    FieldNamed(&'static [&'static str]),
    Rust,
    JsTs(&'static [&'static str]),
    Python(&'static [&'static str]),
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
    pub(crate) family: LanguageFamily,
    pub(crate) capabilities: LanguageCapabilities,
    pub(crate) dep_graph: Option<DepGraphSpec>,
    pub(crate) callable_kinds: &'static [&'static str],
    pub(crate) type_kinds: &'static [&'static str],
    pub(crate) type_alt_name_field: Option<(&'static str, &'static str)>,
    pub(crate) symbol_container_kinds: &'static [&'static str],
    pub(crate) type_member_kinds: &'static [&'static str],
    pub(crate) import_kinds: &'static [&'static str],
    pub(crate) logical_op_tokens: &'static [&'static str],
    pub(crate) interpolated_string_kind: Option<&'static str>,
    pub(crate) interpolation_child_kinds: &'static [&'static str],
    extract_callable_fn: for<'tree, 'src> fn(
        Node<'tree>,
        &'src str,
        &'static [&'static str],
    ) -> Option<CallableNode<'tree>>,
    parameter_extractor: ParameterExtractor,
    custom_import_counter: Option<fn(Node<'_>, &str) -> usize>,
    public_item_strategy: PublicItemStrategy,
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

    /// Extract the enclosing container segment name for qualified symbol anchors
    /// (types, Rust `impl_item` trait/type headers, and language-specific modules/namespaces).
    pub(crate) fn extract_container_name(&self, node: Node<'_>, source: &str) -> Option<String> {
        let kind = node.kind();
        if self.family == LanguageFamily::Rust && kind == "impl_item" {
            let ty = node
                .child_by_field_name("type")?
                .utf8_text(source.as_bytes())
                .ok()?;
            return if let Some(tr) = node
                .child_by_field_name("trait")
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
            {
                Some(format!("{tr}::{ty}"))
            } else {
                Some(ty.to_string())
            };
        }
        if let Some(type_name) = self.extract_type_name(node, source) {
            return Some(type_name);
        }
        if self.symbol_container_kinds.contains(&kind) {
            return node
                .child_by_field_name(NAME_FIELD)?
                .utf8_text(source.as_bytes())
                .ok()
                .map(str::to_string);
        }
        None
    }

    pub(crate) fn extract_parameters(&self, parameters: Node<'_>, source: &str) -> Vec<String> {
        match self.parameter_extractor {
            ParameterExtractor::FieldNamed(kinds) => {
                ast::field_named_parameter_names(parameters, source, kinds)
            }
            ParameterExtractor::Rust => ast::rust_parameter_names(parameters, source),
            ParameterExtractor::JsTs(kinds) => {
                ast::js_ts_parameter_names(parameters, source, kinds)
            }
            ParameterExtractor::Python(kinds) => {
                ast::python_parameter_names(parameters, source, kinds)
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
                const RUST_PUBLIC_EXTRA_KINDS: &[&str] =
                    &["type_item", "const_item", "static_item", "mod_item"];
                let mut cursor = root.walk();
                root.named_children(&mut cursor)
                    .filter(|child| {
                        if !include_tests && self.is_inline_test_item(*child, source) {
                            return false;
                        }
                        let kind = child.kind();
                        let is_item = self.callable_kinds.contains(&kind)
                            || (self.type_kinds.contains(&kind) && kind != "impl_item")
                            || self.import_kinds.contains(&kind)
                            || RUST_PUBLIC_EXTRA_KINDS.contains(&kind);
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

    pub(crate) fn is_interpolation_node_kind(&self, kind: &str) -> bool {
        self.interpolation_child_kinds.contains(&kind)
    }

    pub(crate) fn can_contain_interpolation(&self, kind: &str) -> bool {
        !self.interpolation_child_kinds.is_empty()
            && self.interpolated_string_kind.is_none_or(|req| req == kind)
    }

    /// Returns `true` when `node` is an interpolated string literal containing
    /// at least one interpolation child for this language family.
    pub(crate) fn has_interpolation_child(&self, node: Node<'_>) -> bool {
        self.can_contain_interpolation(node.kind()) && self.subtree_has_interpolation_child(node)
    }

    fn subtree_has_interpolation_child(&self, node: Node<'_>) -> bool {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if self.is_interpolation_node_kind(child.kind())
                || self.subtree_has_interpolation_child(child)
            {
                return true;
            }
        }
        false
    }

    pub(crate) fn is_inline_test_item(&self, node: Node<'_>, source: &str) -> bool {
        self.family == LanguageFamily::Rust
            && node.is_named()
            && !matches!(node.kind(), "attribute_item" | "inner_attribute_item")
            && !is_comment_node_kind(node.kind())
            && has_rust_inline_test_attribute(node, source)
    }

    pub(crate) fn is_inside_inline_test_item(&self, node: Node<'_>, source: &str) -> bool {
        if self.family != LanguageFamily::Rust {
            return false;
        }
        let mut current = Some(node);
        while let Some(candidate) = current {
            if self.is_inline_test_item(candidate, source) {
                return true;
            }
            current = candidate.parent();
        }
        false
    }
}

pub(crate) fn is_any_interpolation_node_kind(kind: &str) -> bool {
    all_specs()
        .iter()
        .any(|spec| spec.is_interpolation_node_kind(kind))
}

const STANDARD_LOGICAL_OPS: &[&str] = &["&&", "||"];
const WORD_LOGICAL_OPS: &[&str] = &["&&", "||", "and", "or"];
const LEAN_LOGICAL_OPS: &[&str] = &["&&", "||", "∧", "∨", "/\\", "\\/"];

/// Indexed directly by `LanguageFamily as usize`.
pub(crate) const FAMILY_SPECS: [LanguageSpec; 7] = [
    // 0: Rust
    LanguageSpec {
        family: LanguageFamily::Rust,
        capabilities: CAP_RUST,
        dep_graph: Some(RUST_DEP_GRAPH),
        callable_kinds: &[FUNCTION_ITEM],
        type_kinds: &["struct_item", "enum_item", "trait_item", "impl_item"],
        type_alt_name_field: Some(("impl_item", "type")),
        symbol_container_kinds: &["mod_item"],
        type_member_kinds: &[
            "field_declaration",
            "enum_variant",
            FUNCTION_ITEM,
            "function_signature_item",
            "associated_type",
            "type_item",
            "const_item",
        ],
        import_kinds: &["use_declaration"],
        logical_op_tokens: STANDARD_LOGICAL_OPS,
        interpolated_string_kind: None,
        interpolation_child_kinds: &[],
        extract_callable_fn: ast::extract_declared_callable,
        parameter_extractor: ParameterExtractor::Rust,
        custom_import_counter: None,
        public_item_strategy: PublicItemStrategy::Rust,
    },
    // 1: JavaScriptTypeScript
    LanguageSpec {
        family: LanguageFamily::JavaScriptTypeScript,
        capabilities: CAP_JS_TS,
        dep_graph: Some(JS_TS_DEP_GRAPH),
        callable_kinds: &[
            FUNCTION_DECLARATION,
            GENERATOR_FUNCTION_DECLARATION,
            METHOD_DEFINITION,
            ARROW_FUNCTION,
            "function_expression",
            "generator_function",
        ],
        type_kinds: &[
            "class_declaration",
            "abstract_class_declaration",
            "interface_declaration",
            "type_alias_declaration",
        ],
        type_alt_name_field: None,
        symbol_container_kinds: &["class", "module", "internal_module"],
        type_member_kinds: &[
            METHOD_DEFINITION,
            "public_field_definition",
            "field_definition",
            "property_signature",
            "method_signature",
        ],
        import_kinds: &["import_statement"],
        logical_op_tokens: STANDARD_LOGICAL_OPS,
        interpolated_string_kind: Some("template_string"),
        interpolation_child_kinds: &["template_substitution"],
        extract_callable_fn: ast::extract_js_ts_callable,
        parameter_extractor: ParameterExtractor::JsTs(&[
            "required_parameter",
            "optional_parameter",
            "assignment_pattern",
            "rest_pattern",
            "object_pattern",
            "array_pattern",
        ]),
        custom_import_counter: Some(ast::count_js_ts_imports),
        public_item_strategy: PublicItemStrategy::Custom(public_items::count_js_ts_public_items),
    },
    // 2: Python
    LanguageSpec {
        family: LanguageFamily::Python,
        capabilities: CAP_PYTHON,
        dep_graph: Some(PYTHON_DEP_GRAPH),
        callable_kinds: &[FUNCTION_DEFINITION],
        type_kinds: &["class_definition"],
        type_alt_name_field: None,
        symbol_container_kinds: &[],
        type_member_kinds: &[FUNCTION_DEFINITION, "assignment"],
        import_kinds: &["import_statement", "import_from_statement"],
        logical_op_tokens: WORD_LOGICAL_OPS,
        interpolated_string_kind: None,
        interpolation_child_kinds: &["interpolation"],
        extract_callable_fn: ast::extract_declared_callable,
        parameter_extractor: ParameterExtractor::Python(&[
            "default_parameter",
            "typed_parameter",
            "typed_default_parameter",
            "list_splat",
            "list_splat_pattern",
            "dictionary_splat",
            "dictionary_splat_pattern",
        ]),
        custom_import_counter: None,
        public_item_strategy: PublicItemStrategy::Custom(public_items::count_python_public_items),
    },
    // 3: Go
    LanguageSpec {
        family: LanguageFamily::Go,
        capabilities: CAP_GO,
        dep_graph: None,
        callable_kinds: &[FUNCTION_DECLARATION, METHOD_DECLARATION],
        type_kinds: &["type_spec"],
        type_alt_name_field: None,
        symbol_container_kinds: &[],
        type_member_kinds: &["field_declaration", "method_elem"],
        import_kinds: &["import_declaration"],
        logical_op_tokens: STANDARD_LOGICAL_OPS,
        interpolated_string_kind: None,
        interpolation_child_kinds: &[],
        extract_callable_fn: ast::extract_declared_callable,
        parameter_extractor: ParameterExtractor::Go,
        custom_import_counter: Some(ast::count_go_imports),
        public_item_strategy: PublicItemStrategy::Custom(public_items::count_go_public_items),
    },
    // 4: Java
    LanguageSpec {
        family: LanguageFamily::Java,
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
        symbol_container_kinds: &[],
        type_member_kinds: &[
            METHOD_DECLARATION,
            "constructor_declaration",
            "compact_constructor_declaration",
            "field_declaration",
            "enum_constant",
        ],
        import_kinds: &["import_declaration"],
        logical_op_tokens: STANDARD_LOGICAL_OPS,
        interpolated_string_kind: None,
        interpolation_child_kinds: &[],
        extract_callable_fn: ast::extract_declared_callable,
        parameter_extractor: ParameterExtractor::FieldNamed(&[
            "formal_parameter",
            "spread_parameter",
        ]),
        custom_import_counter: None,
        public_item_strategy: PublicItemStrategy::Java,
    },
    // 5: CSharp
    LanguageSpec {
        family: LanguageFamily::CSharp,
        capabilities: CAP_CSHARP,
        dep_graph: Some(CSHARP_DEP_GRAPH),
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
        symbol_container_kinds: &["namespace_declaration", "file_scoped_namespace_declaration"],
        type_member_kinds: &[
            METHOD_DECLARATION,
            "constructor_declaration",
            "field_declaration",
            "property_declaration",
            "enum_member_declaration",
            "indexer_declaration",
            "operator_declaration",
            "conversion_operator_declaration",
            "destructor_declaration",
            "event_declaration",
            "event_field_declaration",
        ],
        import_kinds: &["using_directive"],
        logical_op_tokens: STANDARD_LOGICAL_OPS,
        interpolated_string_kind: None,
        interpolation_child_kinds: &["interpolation"],
        extract_callable_fn: ast::extract_declared_callable,
        parameter_extractor: ParameterExtractor::FieldNamed(&["parameter"]),
        custom_import_counter: Some(ast::count_csharp_imports),
        public_item_strategy: PublicItemStrategy::Custom(public_items::count_csharp_public_items),
    },
    // 6: Lean
    LanguageSpec {
        family: LanguageFamily::Lean,
        capabilities: CAP_LEAN,
        dep_graph: Some(LEAN_DEP_GRAPH),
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
        symbol_container_kinds: &["namespace"],
        type_member_kinds: &["field", "ctor_alt"],
        import_kinds: &["import", "import_cmd"],
        logical_op_tokens: LEAN_LOGICAL_OPS,
        interpolated_string_kind: Some("interpolated_str"),
        interpolation_child_kinds: &["interpolation"],
        extract_callable_fn: ast::extract_lean_callable,
        parameter_extractor: ParameterExtractor::Lean,
        custom_import_counter: None,
        public_item_strategy: PublicItemStrategy::Lean,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_privacy(
        language: tree_sitter::Language,
        family: LanguageFamily,
        source: &str,
    ) -> Vec<(String, bool)> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(source, None).unwrap();
        let spec = family.spec();
        let mut out = Vec::new();
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            if let Some(callable) = spec.extract_callable(node, source)
                && let Some(name) = callable.name
            {
                out.push((
                    name.clone(),
                    family.is_private_callable(node, &name, source),
                ));
            }
            ast::push_named_children(node, &mut stack);
        }
        out
    }

    #[test]
    fn classifies_private_callables_accurately_for_rust_go_csharp_and_lean() {
        type PrivacyCase = (
            tree_sitter::Language,
            LanguageFamily,
            &'static str,
            &'static [(&'static str, bool)],
        );
        let cases: &[PrivacyCase] = &[
            (
                tree_sitter_rust::LANGUAGE.into(),
                LanguageFamily::Rust,
                "fn private_lower() {}\nfn PrivateUpper() {}\npub(self) fn self_only() {}\npub(crate) fn crate_vis() {}\npub(super) fn super_vis() {}\npub fn public_fn() {}\n",
                &[
                    ("private_lower", true),
                    ("PrivateUpper", true),
                    ("self_only", true),
                    ("crate_vis", false),
                    ("super_vis", false),
                    ("public_fn", false),
                ],
            ),
            (
                tree_sitter_go::LANGUAGE.into(),
                LanguageFamily::Go,
                "package p\ntype S struct{}\nfunc helperFn() {}\nfunc ExportedFn() {}\nfunc (s S) helperMethod() {}\nfunc (s S) ExportedMethod() {}\n",
                &[
                    ("helperFn", true),
                    ("ExportedFn", false),
                    ("helperMethod", true),
                    ("ExportedMethod", false),
                ],
            ),
            (
                tree_sitter_c_sharp::LANGUAGE.into(),
                LanguageFamily::CSharp,
                "interface IFoo { void InterfaceDefaultPublic() {} }\nclass C : IFoo { void ImplicitPrivate() {} private void ExplicitPrivate() {} public void PublicMethod() {} internal void InternalMethod() {} protected void ProtectedMethod() {} void IFoo.InterfaceDefaultPublic() {} }\n",
                &[
                    ("InterfaceDefaultPublic", false),
                    ("ImplicitPrivate", true),
                    ("ExplicitPrivate", true),
                    ("PublicMethod", false),
                    ("InternalMethod", false),
                    ("ProtectedMethod", false),
                    ("InterfaceDefaultPublic", false),
                ],
            ),
            (
                tree_sitter_lean::LANGUAGE.into(),
                LanguageFamily::Lean,
                "/-- Not private at all -/\ndef visible (x : Nat) : Nat := x\nprivate def hidden (x : Nat) : Nat := x\n",
                &[("visible", false), ("hidden", true)],
            ),
        ];
        for (lang, family, source, expected) in cases {
            let actual = collect_privacy(lang.clone(), *family, source);
            let expected_owned: Vec<(String, bool)> = expected
                .iter()
                .map(|(n, p)| ((*n).to_owned(), *p))
                .collect();
            assert_eq!(actual, expected_owned, "{family:?}");
        }
    }
}
