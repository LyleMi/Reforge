pub(crate) mod assertions;
pub(crate) mod ast;
mod calls;
pub(crate) mod diff_syntax;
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
    ATTRIBUTE_KIND, DepGraphSpec, FUNCTION_DECLARATION, FUNCTION_DEFINITION, FUNCTION_ITEM,
    IDENTIFIER_KIND, METHOD_DECLARATION, METHOD_DEFINITION, NAME_FIELD, RustVisibility,
    child_by_kind, expand_rust_use_argument, has_modifier_token, is_comment_node_kind,
    push_named_children, rust_visibility, rust_visibility_scope_segments,
};
pub(crate) use calls::{
    call_arguments_node, extract_call_or_creation_callee_text, extract_callee_text,
    is_call_node_kind, strip_generic_args, terminal_callee_name, unwrap_argument_wrapper,
};
pub(crate) use literals::{
    blank_byte_ranges, decode_ast_string_literal, decode_ast_string_or_char_literal,
};
pub(crate) use node_kinds::{
    ATTRIBUTE_ANNOTATION_KINDS, BRANCH_DECISION_KINDS, COLLECTION_NODE_KINDS, LOOP_NODE_KINDS,
    NESTING_CONTAINER_KINDS, PATTERN_MATCH_KINDS, SUBSCRIPT_KINDS, is_char_literal_kind,
    is_static_string_node_kind, is_string_literal_kind,
};
pub(crate) use public_items::collect_js_module_exports;
pub(crate) use registry::{
    adapter_for_source, language_name_for_path, language_names_with, spec_for_path,
};
pub use rust_attrs::{RustTestItemKind, RustTestSpan};
pub(crate) use rust_attrs::{
    inline_rust_test_items_in_tree, inline_rust_test_spans_in_tree, is_rust_test_attribute_in_tree,
    preceding_rust_attributes, rust_attribute_name_and_args, rust_test_functions_in_tree,
};
pub(crate) use specs::{LanguageCapability, LanguageFamily, LanguageSpec};
pub(crate) use syntax_queries::{
    clean_block_comment_line, collect_comment_nodes, comment_body, extract_comment_lines_in_tree,
};
pub(crate) use vue::{has_vue_sfc_tag, vue_script_source};
