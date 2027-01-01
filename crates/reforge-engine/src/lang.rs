pub(crate) mod assertions;
pub(crate) mod ast;
mod calls;
pub(crate) mod diff_syntax;
mod imports;
mod literals;
mod node_kinds;
mod public_items;
mod registry;
mod rust_attrs;
pub(crate) mod specs;
pub(crate) mod syntax_queries;
mod vue;

pub use assertions::AssertionHit;
pub(crate) use ast::{
    FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM, IDENTIFIER_KIND, METHOD_DECLARATION,
    METHOD_DEFINITION, NAME_FIELD, RustVisibility, any_named_descendant, callable_body_node,
    callable_parameters_node, child_by_kind, count_direct_named_children, count_record_parameters,
    csharp_switch_section_case_nodes, direct_binary_operator, enclosing_rust_impl_trait,
    expand_rust_use_argument, first_non_comment_named_child, has_modifier_token, identifier_like,
    is_comment_node_kind, is_equality_operator, js_expression_name, node_compact_text,
    node_line_span, node_text, node_trimmed_text, non_comment_named_children,
    record_parameter_list, rust_visibility, rust_visibility_scope_segments, unary_op_and_operand,
    unwrap_python_decorated_def, walk_named_tree,
};
pub(crate) use calls::{
    call_argument_nodes, call_arguments_node, extract_call_or_creation_callee_text,
    extract_callee_text, is_call_node_kind, strip_generic_args, terminal_callee_name,
    unwrap_argument_wrapper,
};
pub(crate) use imports::{
    PythonImportStatement, extract_js_call_import_target, extract_normalized_import_target,
    javascript_import_specifiers, lean_import_modules, parse_csharp_using_parts,
    python_import_statements,
};
pub(crate) use literals::{
    blank_byte_ranges, decode_ast_string_literal, decode_ast_string_or_char_literal,
};
pub(crate) use node_kinds::{
    ANONYMOUS_CALLABLE_KINDS, ATTRIBUTE_ANNOTATION_KINDS, BRANCH_DECISION_KINDS,
    COLLECTION_NODE_KINDS, CSHARP_NAMESPACE_KINDS, LOOP_NODE_KINDS, NESTING_CONTAINER_KINDS,
    PATTERN_MATCH_KINDS, SUBSCRIPT_KINDS, is_char_literal_kind, is_number_literal_kind,
    is_static_string_node_kind, is_string_literal_kind,
};
pub(crate) use public_items::collect_js_module_exports;
pub(crate) use registry::{
    adapter_for_source, language_has_capability, language_name_for_path, language_names_with,
    spec_for_path,
};
pub use rust_attrs::{RustTestItemKind, RustTestSpan, RustTestSummary};
pub(crate) use rust_attrs::{
    collect_rust_inline_test_spans, collect_rust_test_summary_in_tree, preceding_rust_attributes,
    rust_attribute_name_and_args, rust_name_value_attribute,
};
pub(crate) use specs::{
    DepGraphSpec, DirectoryIndexPolicy, LanguageCapability, LanguageFamily, LanguageSpec,
};
pub(crate) use syntax_queries::{
    clean_block_comment_line, collect_comment_nodes, comment_body, extract_comment_lines_in_tree,
    strip_comments_and_strings_in_tree,
};
pub(crate) use vue::{has_vue_sfc_tag, vue_script_source};
