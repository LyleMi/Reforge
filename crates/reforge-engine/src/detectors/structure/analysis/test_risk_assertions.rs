use tree_sitter::Node;

use crate::lang::LanguageFamily;

pub(super) fn inspect_test_body_ast(
    body: Node<'_>,
    source: &str,
    family: LanguageFamily,
) -> (bool, bool) {
    let mut has_assertion = false;
    let mut has_negative = false;
    walk_test_body(body, source, family, &mut has_assertion, &mut has_negative);
    (has_assertion, has_negative)
}

fn walk_test_body(
    node: Node<'_>,
    source: &str,
    family: LanguageFamily,
    has_assertion: &mut bool,
    has_negative: &mut bool,
) {
    if node.kind().contains("comment") {
        return;
    }

    if is_assertion_ast_node(node, source, family) {
        *has_assertion = true;
        if assertion_node_tests_negative_or_boundary(node, source, family) {
            *has_negative = true;
        }
    } else if is_standalone_negative_test_node(node, source, family) {
        *has_assertion = true;
        *has_negative = true;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_test_body(child, source, family, has_assertion, has_negative);
    }
}

fn is_assertion_ast_node(node: Node<'_>, source: &str, family: LanguageFamily) -> bool {
    let kind = node.kind();
    match family {
        LanguageFamily::Rust => {
            kind == "macro_invocation"
                && node
                    .child_by_field_name("macro")
                    .and_then(|m| m.utf8_text(source.as_bytes()).ok())
                    .is_some_and(|name| {
                        name.starts_with("assert") || name.starts_with("debug_assert")
                    })
        }
        LanguageFamily::Python => {
            kind == "assert_statement"
                || (kind == "call"
                    && node
                        .child_by_field_name("function")
                        .and_then(|f| f.utf8_text(source.as_bytes()).ok())
                        .is_some_and(|name| {
                            let lower = name.to_ascii_lowercase();
                            lower.contains("assert") || lower == "pytest.raises"
                        }))
        }
        LanguageFamily::JavaScriptTypeScript => {
            kind == "call_expression"
                && node
                    .child_by_field_name("function")
                    .and_then(|f| f.utf8_text(source.as_bytes()).ok())
                    .is_some_and(|name| {
                        let lower = name.to_ascii_lowercase();
                        lower == "expect"
                            || lower.starts_with("expect(")
                            || lower.starts_with("assert")
                            || lower.contains(".assert")
                    })
        }
        LanguageFamily::Go => {
            kind == "call_expression"
                && node
                    .child_by_field_name("function")
                    .and_then(|f| f.utf8_text(source.as_bytes()).ok())
                    .is_some_and(|name| {
                        let lower = name.to_ascii_lowercase();
                        lower.starts_with("t.error")
                            || lower.starts_with("t.fatal")
                            || lower.starts_with("require.")
                            || lower.starts_with("assert.")
                    })
        }
        _ => {
            matches!(
                kind,
                "method_invocation"
                    | "invocation_expression"
                    | "call_expression"
                    | "call"
                    | "function_call_expression"
                    | "member_call_expression"
            ) && node
                .utf8_text(source.as_bytes())
                .ok()
                .is_some_and(|text| {
                    let head = text.split('(').next().unwrap_or(text).to_ascii_lowercase();
                    head.contains("assert") || head.contains("expect") || head.contains("should")
                })
        }
    }
}

fn is_standalone_negative_test_node(node: Node<'_>, source: &str, family: LanguageFamily) -> bool {
    let Ok(text) = node.utf8_text(source.as_bytes()) else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    match family {
        LanguageFamily::Rust => {
            node.kind() == "call_expression"
                && (lower.ends_with(".unwrap_err()") || lower.contains(".expect_err("))
        }
        LanguageFamily::Python => {
            node.kind() == "call"
                && (lower.starts_with("pytest.raises(") || lower.contains("assertraises("))
        }
        LanguageFamily::Go => {
            node.kind() == "if_statement"
                && (lower.contains("err == nil") || lower.contains("err != nil"))
                && (lower.contains("t.error") || lower.contains("t.fatal"))
        }
        _ => false,
    }
}

fn assertion_node_tests_negative_or_boundary(
    node: Node<'_>,
    source: &str,
    family: LanguageFamily,
) -> bool {
    let target = if family == LanguageFamily::JavaScriptTypeScript {
        enclosing_call_chain(node)
    } else {
        node
    };
    let Ok(raw) = target.utf8_text(source.as_bytes()) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();

    const ASSERTION_NEGATIVE_MARKERS: &[&str] = &[
        "is_err()",
        "unwrap_err()",
        "expect_err(",
        "is_none()",
        "is_empty()",
        "tothrow",
        "to_throw",
        ".rejects",
        "tobenull",
        "tobeundefined",
        "tobefalsy",
        "tobenan",
        "tohavelength(0)",
        ".not.",
        "pytest.raises",
        "assertraises",
        "assertthrows",
        "assert.throws",
        "assertisnone",
        "assertfalse",
        "assertnull",
        "assertempty",
        "require.error",
        "assert.error",
        "require.nil",
        "assert.nil",
        "assert_ne!",
        "err == nil",
        "err != nil",
        "is none",
        "== none",
        "!= none",
        "== null",
        "=== null",
        "== nil",
        "== false",
        "=== false",
        "assert not ",
        "assert!( !",
        "assert!(!",
    ];
    if ASSERTION_NEGATIVE_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return true;
    }

    has_boundary_assertion_value(&raw)
}

fn enclosing_call_chain(mut node: Node<'_>) -> Node<'_> {
    while let Some(parent) = node.parent() {
        if matches!(
            parent.kind(),
            "member_expression" | "call_expression" | "await_expression"
        ) {
            node = parent;
        } else {
            break;
        }
    }
    node
}

fn has_boundary_assertion_value(assertion_text: &str) -> bool {
    let compact: String = assertion_text
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    compact.contains("Err(")
        || compact.contains(",None)")
        || compact.contains(",None,")
        || compact.contains(",null)")
        || compact.contains(",nil)")
        || compact.contains(",false)")
        || compact.contains(",0)")
        || compact.contains(",\"\")")
        || compact.contains(",'')")
        || compact.contains(",[])")
        || compact.contains(",&[])")
        || compact.contains(",Vec::new())")
        || compact.contains("toBe(0)")
        || compact.contains("toBe(false)")
        || compact.contains("toBe(\"\")")
        || compact.contains("toBe('')")
        || compact.contains("toBe(null)")
        || compact.contains("toEqual([])")
        || compact.contains("toEqual({})")
        || compact.contains("==0")
        || compact.contains("==\"\"")
        || compact.contains("==''")
        || compact.contains("==[]")
}
