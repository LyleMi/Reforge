use std::collections::BTreeSet;

use tree_sitter::Node;

use crate::lang::{FUNCTION_DECLARATION, FUNCTION_ITEM, LanguageFamily, child_by_kind};

pub(super) fn collect_js_module_exports(root: Node<'_>, source: &str) -> (bool, BTreeSet<String>) {
    let mut is_module = false;
    let mut exported = BTreeSet::new();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        let kind = child.kind();
        if kind == "import_statement" {
            is_module = true;
        } else if kind == "export_statement" {
            is_module = true;
            if let Ok(text) = child.utf8_text(source.as_bytes()) {
                collect_js_export_statement_names(text, &mut exported);
            }
        } else if let Ok(text) = child.utf8_text(source.as_bytes()) {
            collect_commonjs_export_names(text, &mut exported);
        }
    }
    (is_module, exported)
}

fn collect_js_export_statement_names(text: &str, exported: &mut BTreeSet<String>) {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("export default ") {
        let ident = rest
            .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'))
            .next()
            .unwrap_or("");
        if !ident.is_empty() {
            exported.insert(ident.to_string());
        }
    }
    if let Some(open) = trimmed.find('{')
        && let Some(close) = trimmed[open + 1..].find('}')
    {
        for spec in trimmed[open + 1..open + 1 + close].split(',') {
            let local = spec.split_whitespace().next().unwrap_or("").trim();
            if !local.is_empty() {
                exported.insert(local.to_string());
            }
        }
    }
}

fn collect_commonjs_export_names(text: &str, exported: &mut BTreeSet<String>) {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("exports.") {
            collect_exports_dot_line(rest, exported);
        } else if trimmed.starts_with("module.exports")
            && let Some((_, rhs)) = trimmed.split_once('=')
        {
            collect_module_exports_rhs(rhs, exported);
        }
    }
}

fn collect_exports_dot_line(rest: &str, exported: &mut BTreeSet<String>) {
    let Some((lhs, rhs)) = rest.split_once('=') else {
        return;
    };
    insert_js_ident(lhs.trim(), exported);
    let rhs_ident = rhs
        .trim()
        .trim_end_matches(';')
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'))
        .next()
        .unwrap_or("");
    insert_js_ident(rhs_ident, exported);
}

fn collect_module_exports_rhs(rhs: &str, exported: &mut BTreeSet<String>) {
    let rhs_trimmed = rhs.trim().trim_end_matches(';');
    let Some(open) = rhs_trimmed.find('{') else {
        insert_js_ident(rhs_trimmed.trim(), exported);
        return;
    };
    let Some(close) = rhs_trimmed[open + 1..].find('}') else {
        return;
    };
    for entry in rhs_trimmed[open + 1..open + 1 + close].split(',') {
        for part in entry.split(':') {
            insert_js_ident(part.trim(), exported);
        }
    }
}

fn insert_js_ident(ident: &str, exported: &mut BTreeSet<String>) {
    if !ident.is_empty()
        && ident
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')
    {
        exported.insert(ident.to_string());
    }
}

pub(super) struct VisibilityContext<'a> {
    pub(super) source: &'a str,
    pub(super) family: LanguageFamily,
    pub(super) js_is_module: bool,
    pub(super) js_exported_names: &'a BTreeSet<String>,
}

pub(super) fn extract_private_helper_name(
    node: Node<'_>,
    ctx: &VisibilityContext<'_>,
) -> Option<String> {
    if is_exempt_callable(node, ctx.source) {
        return None;
    }
    let name = callable_name(node, ctx.source, ctx.family)?;
    if name.starts_with("__") {
        return None;
    }
    is_private_for_family(node, name, ctx).then(|| name.to_string())
}

fn is_exempt_callable(node: Node<'_>, source: &str) -> bool {
    let parent_exempt = node
        .parent()
        .is_some_and(|parent| matches!(parent.kind(), "decorated_definition" | "export_statement"));
    if parent_exempt || is_inside_rust_trait_impl(node, source) {
        return true;
    }
    let Ok(text) = node.utf8_text(source.as_bytes()) else {
        return true;
    };
    let trimmed = text.trim();
    trimmed.starts_with("pub") || trimmed.starts_with("export ") || trimmed.starts_with('@')
}

fn callable_name<'a>(node: Node<'_>, source: &'a str, family: LanguageFamily) -> Option<&'a str> {
    node.child_by_field_name("name")
        .or_else(|| {
            (family == LanguageFamily::Kotlin)
                .then(|| child_by_kind(node, "simple_identifier"))
                .flatten()
        })?
        .utf8_text(source.as_bytes())
        .ok()
        .map(str::trim)
}

fn is_private_for_family(node: Node<'_>, name: &str, ctx: &VisibilityContext<'_>) -> bool {
    let starts_upper = name.chars().next().is_some_and(char::is_uppercase);
    match ctx.family {
        LanguageFamily::Rust => !starts_upper && node.kind() == FUNCTION_ITEM,
        LanguageFamily::Go => !starts_upper && node.kind() == FUNCTION_DECLARATION,
        LanguageFamily::Kotlin => has_modifiers_private(node, ctx.source) || name.starts_with('_'),
        LanguageFamily::Java => has_modifiers_private(node, ctx.source),
        LanguageFamily::CSharp => has_child_keyword(node, ctx.source, "modifier", "private"),
        LanguageFamily::Php => {
            has_child_keyword(node, ctx.source, "visibility_modifier", "private")
                || name.starts_with('_')
        }
        LanguageFamily::JavaScriptTypeScript => {
            !starts_upper
                && !ctx.js_exported_names.contains(name)
                && (name.starts_with('_')
                    || (node.kind() == FUNCTION_DECLARATION && ctx.js_is_module))
        }
        _ => !starts_upper && name.starts_with('_'),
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

fn is_inside_rust_trait_impl(node: Node<'_>, source: &str) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        if parent.kind() == "impl_item" {
            let header = parent
                .utf8_text(source.as_bytes())
                .ok()
                .and_then(|text| text.split('{').next())
                .unwrap_or("");
            if header.contains(" for ") {
                return true;
            }
        }
        current = parent.parent();
    }
    false
}
