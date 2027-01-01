//! Shared Tree-sitter AST node-kind tables (single source of truth across detectors).

const STRING_LITERAL_EXTRA_KINDS: &[&str] = &[
    "raw_string_literal",
    "interpreted_string_literal",
    "str_lit",
    "interpolated_str",
];

const NUMBER_LITERAL_EXTRA_KINDS: &[&str] = &[
    "imaginary_literal",
    "num_lit",
    "scientific_lit",
    "int_literal",
];

pub(crate) fn is_string_literal_kind(kind: &str) -> bool {
    kind.contains("string") || STRING_LITERAL_EXTRA_KINDS.contains(&kind)
}

pub(crate) fn is_static_string_node_kind(kind: &str) -> bool {
    matches!(
        kind,
        "string"
            | "string_literal"
            | "raw_string_literal"
            | "template_string"
            | "interpreted_string_literal"
            | "verbatim_string_literal"
            | "str_lit"
    )
}

pub(crate) fn is_char_literal_kind(kind: &str) -> bool {
    matches!(kind, "char_literal" | "character_literal" | "rune_literal")
}

pub(crate) fn is_number_literal_kind(kind: &str) -> bool {
    kind.contains("number")
        || kind.contains("integer")
        || kind.contains("float")
        || NUMBER_LITERAL_EXTRA_KINDS.contains(&kind)
}

pub(crate) const JS_TS_CALLABLE_KINDS: &[&str] = &[
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "arrow_function",
    "function_expression",
    "generator_function",
];

pub(crate) const ANONYMOUS_CALLABLE_KINDS: &[&str] = &[
    "closure_expression",
    "func_literal",
    "lambda",
    "lambda_expression",
    "anonymous_method_expression",
];

pub(crate) const LOOP_NODE_KINDS: &[&str] = &[
    "for_expression",
    "while_expression",
    "loop_expression",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
    "enhanced_for_statement",
    "foreach_statement",
    "for_loop",
];

pub(crate) const BRANCH_DECISION_KINDS: &[&str] = &[
    "if_expression",
    "if_statement",
    "elif_clause",
    "for_expression",
    "for_statement",
    "for_in_statement",
    "enhanced_for_statement",
    "foreach_statement",
    "while_expression",
    "while_statement",
    "do_statement",
    "loop_expression",
    "match_arm",
    "match_alt",
    "switch_case",
    "switch_default",
    "switch_rule",
    "switch_block_statement_group",
    "switch_section",
    "switch_expression_arm",
    "expression_case",
    "type_case",
    "communication_case",
    "default_case",
    "case_clause",
    "catch_clause",
    "except_clause",
    "conditional_expression",
    "ternary_expression",
    "if_then_else",
    "for_loop",
    "do_try",
    "by_cases",
    "induction",
    "tactic_case",
];

pub(crate) const NESTING_CONTAINER_KINDS: &[&str] = &[
    "if_expression",
    "if_statement",
    "for_expression",
    "for_statement",
    "for_in_statement",
    "enhanced_for_statement",
    "foreach_statement",
    "while_expression",
    "while_statement",
    "do_statement",
    "loop_expression",
    "match_expression",
    "match_statement",
    "switch_statement",
    "switch_expression",
    "expression_switch_statement",
    "type_switch_statement",
    "select_statement",
    "try_statement",
    "try_with_resources_statement",
    "if_then_else",
    "match",
    "for_loop",
    "do_try",
    "induction",
];

pub(crate) const ATTRIBUTE_ANNOTATION_KINDS: &[&str] = &[
    "attribute_item",
    "inner_attribute_item",
    "decorator",
    "annotation",
    "marker_annotation",
    "attribute",
    "attributes",
    "attribute_cmd",
    "attribute_list",
];

pub(crate) const PATTERN_MATCH_KINDS: &[&str] = &[
    "match_pattern",
    "switch_case",
    "expression_case",
    "switch_rule",
    "switch_block_statement_group",
    "switch_section",
    "switch_expression_arm",
    "case_clause",
];

pub(crate) const COLLECTION_NODE_KINDS: &[&str] = &[
    "array_expression",
    "array",
    "list",
    "set",
    "tuple",
    "tuple_expression",
    "literal_value",
    "array_initializer",
    "collection_expression",
    "initializer_expression",
];

pub(crate) const SUBSCRIPT_KINDS: &[&str] = &[
    "index_expression",
    "subscript_expression",
    "subscript",
    "element_access_expression",
    "array_access",
];

pub(crate) const CALL_EXPRESSION_KINDS: &[&str] =
    &["call_expression", "call", "invocation_expression"];

pub(crate) const METHOD_CALL_KINDS: &[&str] = &["method_invocation"];

pub(crate) const CSHARP_NAMESPACE_KINDS: &[&str] =
    &["namespace_declaration", "file_scoped_namespace_declaration"];

pub(crate) const CSHARP_SCOPE_KINDS: &[&str] = &[
    "namespace_declaration",
    "file_scoped_namespace_declaration",
    "declaration_list",
];
