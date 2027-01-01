//! Pure Tree-sitter AST import target extractors shared by `facts` and `detectors`.

use tree_sitter::{Node, Tree};

use super::ast::{
    IDENTIFIER_KIND, child_by_kind, expand_rust_use_argument, first_non_comment_named_child,
    identifier_like, is_comment_node_kind, node_text, node_trimmed_text, walk_named_tree,
};
use super::calls::call_arguments_node;
use super::literals::decode_ast_string_literal;
use super::specs::LanguageFamily;

#[derive(Debug, Clone)]
pub(crate) struct PythonImportStatement {
    pub(crate) dots: usize,
    pub(crate) module: Vec<String>,
    pub(crate) names: Vec<String>,
}

pub(crate) struct ParsedCSharpUsing<'tree> {
    pub(crate) is_global: bool,
    pub(crate) is_static: bool,
    pub(crate) has_eq: bool,
    pub(crate) named_children: Vec<Node<'tree>>,
}

pub(crate) fn parse_csharp_using_parts<'tree>(node: Node<'tree>) -> ParsedCSharpUsing<'tree> {
    let (mut is_global, mut is_static, mut has_eq) = (false, false, false);
    let mut named_children = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if !child.is_named() {
            match child.kind() {
                "global" => is_global = true,
                "static" => is_static = true,
                "=" => has_eq = true,
                _ => {}
            }
        } else if !is_comment_node_kind(child.kind()) {
            named_children.push(child);
        }
    }
    ParsedCSharpUsing {
        is_global,
        is_static,
        has_eq,
        named_children,
    }
}

pub(crate) fn extract_normalized_import_target(
    family: LanguageFamily,
    node: Node<'_>,
    source: &str,
) -> Option<String> {
    match family {
        LanguageFamily::Rust => match node.kind() {
            "use_declaration" => {
                let entries: Vec<String> =
                    expand_rust_use_argument(node.child_by_field_name("argument")?, source)
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.join("::"))
                        .collect();
                (!entries.is_empty()).then(|| entries.join("; "))
            }
            "extern_crate_declaration" | "mod_item" => {
                node_trimmed_text(node.child_by_field_name("name")?, source).map(str::to_string)
            }
            _ => None,
        },
        LanguageFamily::Python => expand_python_import(node, source),
        LanguageFamily::JavaScriptTypeScript => {
            let src = js_import_source_node(node)?;
            decode_import_string(src, source)
        }
        LanguageFamily::Go => decode_import_string(node.child_by_field_name("path")?, source),
        LanguageFamily::Java => extract_java_import_target(node, source),
        LanguageFamily::CSharp => extract_csharp_using_target(node, source),
        LanguageFamily::Lean => extract_lean_import_target(node, source),
    }
}

pub(crate) fn lean_import_modules(tree: &Tree, source: &str) -> Vec<Vec<String>> {
    let mut imports = Vec::new();
    walk_named_tree(tree.root_node(), |node| {
        if matches!(node.kind(), "import" | "import_cmd") {
            imports.extend(extract_lean_import_segments(node, source));
            collect_same_line_lean_import_continuations(node, source, &mut imports);
            return false;
        }
        true
    });
    imports
}

fn extract_lean_import_target(node: Node<'_>, source: &str) -> Option<String> {
    let mut modules = extract_lean_import_segments(node, source);
    collect_same_line_lean_import_continuations(node, source, &mut modules);
    let entries: Vec<String> = modules
        .into_iter()
        .filter(|segments| !segments.is_empty())
        .map(|segments| segments.join("."))
        .collect();
    (!entries.is_empty()).then(|| entries.join("; "))
}

fn extract_lean_import_segments(node: Node<'_>, source: &str) -> Vec<Vec<String>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| !is_comment_node_kind(child.kind()))
        .filter_map(|child| node_trimmed_text(child, source))
        .filter(|token| !matches!(*token, "public" | "meta" | "all"))
        .filter_map(split_lean_module_token)
        .collect()
}

/// `sloplint-grammar-lean` parses a single module per `import` node, so additional
/// modules on the same line (`import A B C`) appear as trailing same-line siblings
/// (`custom_command`, `ERROR`, or `identifier`).
fn collect_same_line_lean_import_continuations(
    import_node: Node<'_>,
    source: &str,
    out: &mut Vec<Vec<String>>,
) {
    let mut push_node = |node: Node<'_>| {
        if let Some(text) = node_trimmed_text(node, source)
            && let Some(segments) = split_lean_module_token(text)
        {
            out.push(segments);
        }
    };
    let import_row = import_node.end_position().row;
    let mut next = import_node.next_named_sibling();
    while let Some(sibling) = next {
        if sibling.start_position().row != import_row {
            break;
        }
        if is_comment_node_kind(sibling.kind()) {
            next = sibling.next_named_sibling();
            continue;
        }
        match sibling.kind() {
            "custom_command" | "ERROR" => {
                let mut cursor = sibling.walk();
                for child in sibling.named_children(&mut cursor) {
                    if child.start_position().row != import_row {
                        break;
                    }
                    if matches!(child.kind(), "custom_command_head" | "identifier") {
                        push_node(child);
                    }
                }
            }
            "identifier" => push_node(sibling),
            _ => break,
        }
        next = sibling.next_named_sibling();
    }
}

fn split_lean_module_token(module_token: &str) -> Option<Vec<String>> {
    let segments = module_token
        .trim_start_matches('.')
        .split('.')
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    (!segments.is_empty()).then_some(segments)
}

pub(crate) fn extract_js_call_import_target(node: Node<'_>, source: &str) -> Option<String> {
    let args = call_arguments_node(node)?;
    let first = first_non_comment_named_child(args)?;
    if LanguageFamily::JavaScriptTypeScript
        .spec()
        .has_interpolation_child(first)
    {
        return None;
    }
    decode_ast_string_literal(first, source).filter(|s| !s.is_empty())
}

pub(crate) fn javascript_import_specifiers(tree: &Tree, source: &str) -> Vec<String> {
    let mut specifiers = Vec::new();
    walk_named_tree(tree.root_node(), |node| {
        match node.kind() {
            "import_statement" | "export_statement" | "import_require_clause" => {
                if let Some(src) = js_import_source_node(node)
                    && let Some(spec) = decode_ast_string_literal(src, source)
                {
                    specifiers.push(spec);
                }
            }
            "call_expression" => {
                if let Some(func) = node.child_by_field_name("function")
                    && is_js_import_or_require(func, source)
                    && let Some(spec) = extract_js_call_import_target(node, source)
                {
                    specifiers.push(spec);
                }
            }
            _ => {}
        }
        true
    });
    specifiers
}

pub(crate) fn python_import_statements(tree: &Tree, source: &str) -> Vec<PythonImportStatement> {
    let mut imports = Vec::new();
    walk_named_tree(tree.root_node(), |node| match node.kind() {
        "import_statement" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if let Some(target) = unwrap_python_aliased_name(child)
                    && let Some(text) = node_text(target, source)
                {
                    let segments = dotted_segments(text);
                    if !segments.is_empty() {
                        imports.push(PythonImportStatement {
                            dots: 0,
                            module: segments,
                            names: Vec::new(),
                        });
                    }
                }
            }
            false
        }
        "import_from_statement" => {
            if let Some(stmt) = extract_python_from_import(node, source) {
                imports.push(stmt);
            }
            false
        }
        _ => true,
    });
    imports
}

fn js_import_source_node<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    match node.kind() {
        "import_require_clause" => node
            .child_by_field_name("source")
            .or_else(|| child_by_kind(node, "string")),
        _ => node.child_by_field_name("source").or_else(|| {
            child_by_kind(node, "import_require_clause")
                .and_then(|clause| clause.child_by_field_name("source"))
        }),
    }
}

fn is_js_import_or_require(func: Node<'_>, source: &str) -> bool {
    func.kind() == "import"
        || (func.kind() == IDENTIFIER_KIND && node_text(func, source) == Some("require"))
}

fn decode_import_string(node: Node<'_>, source: &str) -> Option<String> {
    decode_ast_string_literal(node, source)
        .or_else(|| node_trimmed_text(node, source).map(str::to_string))
        .filter(|s| !s.is_empty())
}

fn extract_java_import_target(node: Node<'_>, source: &str) -> Option<String> {
    let (mut target, mut wildcard) = (None, false);
    let mut cursor = node.walk();
    for ch in node.named_children(&mut cursor) {
        if is_comment_node_kind(ch.kind()) {
            continue;
        }
        if ch.kind() == "asterisk" {
            wildcard = true;
        } else if let Some(compact) = super::ast::node_compact_text(ch, source) {
            target = Some(compact);
        }
    }
    let mut path = target?;
    if wildcard {
        path.push_str(".*");
    }
    Some(path)
}

fn extract_csharp_using_target(node: Node<'_>, source: &str) -> Option<String> {
    let parsed = parse_csharp_using_parts(node);
    parsed
        .named_children
        .into_iter()
        .filter_map(|ch| super::ast::node_compact_text(ch, source))
        .nth(usize::from(parsed.has_eq))
}

fn unwrap_python_aliased_name<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    if node.kind() == "aliased_import" {
        node.child_by_field_name("name")
    } else {
        Some(node)
    }
}

fn expand_python_import(node: Node<'_>, source: &str) -> Option<String> {
    let extract_name = |ch: Node<'_>| {
        let target = unwrap_python_aliased_name(ch)?;
        let compact: String = node_text(target, source)?
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        (!compact.is_empty()).then_some(compact)
    };
    match node.kind() {
        "import_statement" => {
            let mut cursor = node.walk();
            let entries: Vec<String> = node
                .named_children(&mut cursor)
                .filter_map(extract_name)
                .collect();
            (!entries.is_empty()).then(|| format!("import {}", entries.join(", ")))
        }
        "import_from_statement" => {
            let module = extract_name(node.child_by_field_name("module_name")?)?;
            let sep = if module.ends_with('.') { "" } else { "." };
            let mut cursor = node.walk();
            let mut entries: Vec<String> = node
                .children_by_field_name("name", &mut cursor)
                .filter_map(extract_name)
                .map(|name| format!("{module}{sep}{name}"))
                .collect();
            if entries.is_empty() {
                entries.push(format!("{module}{sep}*"));
            }
            Some(format!("import {}", entries.join("; ")))
        }
        _ => None,
    }
}

fn extract_python_from_import(node: Node<'_>, source: &str) -> Option<PythonImportStatement> {
    let module_node = node.child_by_field_name("module_name")?;
    let (dots, module) = match module_node.kind() {
        "relative_import" => {
            let mut dots = 0usize;
            let mut module = Vec::new();
            let mut cursor = module_node.walk();
            for child in module_node.named_children(&mut cursor) {
                match child.kind() {
                    "import_prefix" => {
                        if let Some(text) = node_text(child, source) {
                            dots = text.chars().filter(|&ch| ch == '.').count();
                        }
                    }
                    "dotted_name" => {
                        if let Some(text) = node_text(child, source) {
                            module = dotted_segments(text);
                        }
                    }
                    _ => {}
                }
            }
            (dots, module)
        }
        "dotted_name" => (0, dotted_segments(node_text(module_node, source)?)),
        _ => return None,
    };

    let mut names = Vec::new();
    let mut cursor = node.walk();
    for child in node.children_by_field_name("name", &mut cursor) {
        if let Some(target) = unwrap_python_aliased_name(child)
            && let Some(trimmed) = node_trimmed_text(target, source)
            && identifier_like(trimmed)
        {
            names.push(trimmed.to_string());
        }
    }

    Some(PythonImportStatement {
        dots,
        module,
        names,
    })
}

fn dotted_segments(text: &str) -> Vec<String> {
    text.split('.')
        .map(str::trim)
        .filter(|seg| identifier_like(seg))
        .map(str::to_string)
        .collect()
}
