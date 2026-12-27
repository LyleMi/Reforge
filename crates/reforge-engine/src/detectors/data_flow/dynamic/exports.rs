use std::collections::BTreeSet;

use super::*;

#[derive(Default)]
pub(super) struct FileExportInfo {
    pub exported_names: BTreeSet<String>,
    pub default_names: BTreeSet<String>,
    pub export_aliases: BTreeMap<String, Vec<String>>,
}

pub(super) fn collect_js_exports(root: Node<'_>, file: &ParsedSourceFile) -> FileExportInfo {
    let mut info = FileExportInfo::default();
    let mut cursor = root.walk();
    for node in root.named_children(&mut cursor) {
        match node.kind() {
            "export_statement" => collect_es_export_statement(node, file, &mut info),
            "expression_statement" => {
                if let Some(expr) = node.named_child(0)
                    && expr.kind() == "assignment_expression"
                {
                    collect_commonjs_export_assignment(expr, file, &mut info);
                }
            }
            _ => {}
        }
    }
    info
}

fn collect_es_export_statement(node: Node<'_>, file: &ParsedSourceFile, info: &mut FileExportInfo) {
    let is_default = has_default_export_keyword(node, file);
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "export_clause" => collect_export_clause(child, file, info),
            NODE_IDENTIFIER if is_default => {
                if let Some(name) = node_text(child, file) {
                    info.exported_names.insert(name.clone());
                    info.default_names.insert(name);
                }
            }
            _ => {}
        }
    }
}

fn collect_export_clause(clause: Node<'_>, file: &ParsedSourceFile, info: &mut FileExportInfo) {
    let mut cursor = clause.walk();
    for spec in clause.named_children(&mut cursor) {
        if spec.kind() != "export_specifier" {
            continue;
        }
        let Some(local) = spec
            .child_by_field_name("name")
            .and_then(|n| node_text(n, file))
        else {
            continue;
        };
        let exported = spec
            .child_by_field_name("alias")
            .and_then(|n| node_text(n, file))
            .unwrap_or_else(|| local.clone());
        info.exported_names.insert(local.clone());
        if exported == "default" {
            info.default_names.insert(local);
        } else if exported != local {
            info.export_aliases.entry(local).or_default().push(exported);
        }
    }
}

fn collect_commonjs_export_assignment(
    expr: Node<'_>,
    file: &ParsedSourceFile,
    info: &mut FileExportInfo,
) {
    let Some(left) = expr.child_by_field_name("left") else {
        return;
    };
    let Some(right) = expr.child_by_field_name("right") else {
        return;
    };
    let Some(left_text) = node_text(left, file) else {
        return;
    };
    let trimmed_left = left_text.trim();
    if trimmed_left == "module.exports" {
        collect_module_exports_rhs(right, file, info);
    } else if let Some(export_name) = trimmed_left
        .strip_prefix("module.exports.")
        .or_else(|| trimmed_left.strip_prefix("exports."))
        && right.kind() == NODE_IDENTIFIER
        && let Some(local) = node_text(right, file)
    {
        info.exported_names.insert(local.clone());
        if export_name != local {
            info.export_aliases
                .entry(local)
                .or_default()
                .push(export_name.to_owned());
        }
    }
}

fn collect_module_exports_rhs(right: Node<'_>, file: &ParsedSourceFile, info: &mut FileExportInfo) {
    match right.kind() {
        NODE_IDENTIFIER => {
            if let Some(name) = node_text(right, file) {
                info.exported_names.insert(name.clone());
                info.default_names.insert(name);
            }
        }
        "object" => {
            let mut cursor = right.walk();
            for prop in right.named_children(&mut cursor) {
                collect_commonjs_object_export(prop, file, info);
            }
        }
        _ => {}
    }
}

fn collect_commonjs_object_export(
    prop: Node<'_>,
    file: &ParsedSourceFile,
    info: &mut FileExportInfo,
) {
    match prop.kind() {
        "shorthand_property_identifier" => {
            if let Some(name) = node_text(prop, file) {
                info.exported_names.insert(name);
            }
        }
        "pair" => {
            if let Some(key) = prop
                .child_by_field_name("key")
                .and_then(|k| node_text(k, file))
                && let Some(val) = prop.child_by_field_name("value")
                && val.kind() == NODE_IDENTIFIER
                && let Some(local) = node_text(val, file)
            {
                info.exported_names.insert(local.clone());
                if key != local {
                    info.export_aliases.entry(local).or_default().push(key);
                }
            }
        }
        _ => {}
    }
}

pub(super) fn export_flags(mut node: Node<'_>, file: &ParsedSourceFile) -> (bool, bool) {
    while let Some(parent) = node.parent() {
        if parent.kind() == "export_statement" {
            return (true, has_default_export_keyword(parent, file));
        }
        if matches!(parent.kind(), "program" | "module") {
            break;
        }
        node = parent;
    }
    (false, false)
}

pub(super) fn has_default_export_keyword(export_node: Node<'_>, file: &ParsedSourceFile) -> bool {
    let mut cursor = export_node.walk();
    export_node
        .children(&mut cursor)
        .any(|child| !child.is_named() && node_text(child, file).as_deref() == Some("default"))
}
