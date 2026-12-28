use std::path::Component;

use super::*;

pub(super) fn static_imports(
    root: &Path,
    file: &ParsedSourceFile,
) -> BTreeMap<String, ImportTarget> {
    let module = stable_path(root, &file.file.path);
    let parent = Path::new(&module).parent().unwrap_or_else(|| Path::new(""));
    let mut collector = ImportCollector {
        parent,
        file,
        imports: BTreeMap::new(),
    };
    collect_container(&mut collector, file.tree.root_node());
    collector.imports
}

struct ImportCollector<'a> {
    parent: &'a Path,
    file: &'a ParsedSourceFile,
    imports: BTreeMap<String, ImportTarget>,
}

impl ImportCollector<'_> {
    fn insert(&mut self, local: String, kind: ImportKind, module_hint: &str, raw_module: &str) {
        self.imports.insert(
            local,
            ImportTarget {
                kind,
                module_hint: module_hint.to_owned(),
                raw_module: raw_module.to_owned(),
            },
        );
    }
}

fn collect_container(ctx: &mut ImportCollector<'_>, container: Node<'_>) {
    let mut cursor = container.walk();
    for node in container.named_children(&mut cursor) {
        match ctx.file.family {
            LanguageFamily::JavaScriptTypeScript => match node.kind() {
                "import_statement" => extract_js_import(ctx, node),
                "lexical_declaration" | "variable_declaration" => {
                    extract_commonjs_require(ctx, node);
                }
                "export_statement" => collect_container(ctx, node),
                _ => {}
            },
            LanguageFamily::Python => match node.kind() {
                "import_statement" => extract_python_import(ctx, node),
                "import_from_statement" => extract_python_from_import(ctx, node),
                "if_statement" | "try_statement" => collect_python_branches(ctx, node),
                _ => {}
            },
            _ => {}
        }
    }
}

fn collect_python_branches(ctx: &mut ImportCollector<'_>, node: Node<'_>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "block" => collect_container(ctx, child),
            "elif_clause" | "else_clause" | "except_clause" | "finally_clause" => {
                collect_python_branches(ctx, child);
            }
            _ => {}
        }
    }
}

fn extract_js_import(ctx: &mut ImportCollector<'_>, node: Node<'_>) {
    if is_type_only_import(node, ctx.file) {
        return;
    }
    let Some(raw_module) = node
        .child_by_field_name("source")
        .and_then(|source| unquote_string(source, ctx.file))
    else {
        return;
    };
    let module_hint = normalize_module_hint(ctx.parent, &raw_module);
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "import_clause" {
            extract_js_import_clause(ctx, child, &module_hint, &raw_module);
        }
    }
}

fn extract_js_import_clause(
    ctx: &mut ImportCollector<'_>,
    clause: Node<'_>,
    module_hint: &str,
    raw_module: &str,
) {
    let mut cursor = clause.walk();
    for child in clause.named_children(&mut cursor) {
        match child.kind() {
            NODE_IDENTIFIER => {
                if let Some(local) = node_text(child, ctx.file) {
                    ctx.insert(
                        local,
                        ImportKind::DefaultOrNamespace,
                        module_hint,
                        raw_module,
                    );
                }
            }
            "namespace_import" => {
                let mut ns_cursor = child.walk();
                if let Some(ident) = child
                    .named_children(&mut ns_cursor)
                    .find(|n| n.kind() == NODE_IDENTIFIER)
                    && let Some(local) = node_text(ident, ctx.file)
                {
                    ctx.insert(local, ImportKind::Namespace, module_hint, raw_module);
                }
            }
            "named_imports" => extract_js_named_imports(ctx, child, module_hint, raw_module),
            _ => {}
        }
    }
}

fn extract_js_named_imports(
    ctx: &mut ImportCollector<'_>,
    named: Node<'_>,
    module_hint: &str,
    raw_module: &str,
) {
    let mut cursor = named.walk();
    for specifier in named.named_children(&mut cursor) {
        if specifier.kind() != "import_specifier" || is_type_only_import(specifier, ctx.file) {
            continue;
        }
        let Some(exported) = specifier
            .child_by_field_name("name")
            .and_then(|n| node_text(n, ctx.file))
        else {
            continue;
        };
        let local = specifier
            .child_by_field_name("alias")
            .and_then(|n| node_text(n, ctx.file))
            .unwrap_or_else(|| exported.clone());
        let kind = if exported == "default" {
            ImportKind::DefaultOrNamespace
        } else {
            ImportKind::Named {
                exported_name: exported,
            }
        };
        ctx.insert(local, kind, module_hint, raw_module);
    }
}

fn extract_commonjs_require(ctx: &mut ImportCollector<'_>, declaration: Node<'_>) {
    let mut cursor = declaration.walk();
    for child in declaration.named_children(&mut cursor) {
        if child.kind() != "variable_declarator" {
            continue;
        }
        let Some(name_node) = child.child_by_field_name("name") else {
            continue;
        };
        let Some(value_node) = child.child_by_field_name("value") else {
            continue;
        };
        if let Some(raw_module) = require_call_specifier(value_node, ctx.file) {
            let module_hint = normalize_module_hint(ctx.parent, &raw_module);
            bind_require_pattern(ctx, name_node, &module_hint, &raw_module);
        } else if value_node.kind() == "member_expression"
            && let Some(object) = value_node.child_by_field_name("object")
            && let Some(raw_module) = require_call_specifier(object, ctx.file)
            && let Some(property) = value_node
                .child_by_field_name("property")
                .and_then(|prop| node_text(prop, ctx.file))
            && name_node.kind() == NODE_IDENTIFIER
            && let Some(local) = node_text(name_node, ctx.file)
        {
            let module_hint = normalize_module_hint(ctx.parent, &raw_module);
            ctx.insert(
                local,
                ImportKind::Named {
                    exported_name: property,
                },
                &module_hint,
                &raw_module,
            );
        }
    }
}

fn bind_require_pattern(
    ctx: &mut ImportCollector<'_>,
    name_node: Node<'_>,
    module_hint: &str,
    raw_module: &str,
) {
    match name_node.kind() {
        NODE_IDENTIFIER => {
            if let Some(local) = node_text(name_node, ctx.file) {
                ctx.insert(
                    local,
                    ImportKind::DefaultOrNamespace,
                    module_hint,
                    raw_module,
                );
            }
        }
        "object_pattern" => {
            let mut cursor = name_node.walk();
            for prop in name_node.named_children(&mut cursor) {
                if let Some((local, exported)) = extract_require_object_binding(prop, ctx.file) {
                    ctx.insert(
                        local,
                        ImportKind::Named {
                            exported_name: exported,
                        },
                        module_hint,
                        raw_module,
                    );
                }
            }
        }
        _ => {}
    }
}

fn extract_python_import(ctx: &mut ImportCollector<'_>, node: Node<'_>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "dotted_name" => {
                if let Some(raw_module) = node_text(child, ctx.file) {
                    let raw_module = raw_module.trim().to_owned();
                    let module_hint = normalize_python_module_hint(ctx.parent, &raw_module);
                    ctx.insert(
                        raw_module.clone(),
                        ImportKind::Namespace,
                        &module_hint,
                        &raw_module,
                    );
                }
            }
            "aliased_import" => {
                let Some(raw_module) = child
                    .child_by_field_name("name")
                    .and_then(|n| node_text(n, ctx.file))
                else {
                    continue;
                };
                let Some(alias) = child
                    .child_by_field_name("alias")
                    .and_then(|n| node_text(n, ctx.file))
                else {
                    continue;
                };
                let raw_module = raw_module.trim().to_owned();
                let module_hint = normalize_python_module_hint(ctx.parent, &raw_module);
                ctx.insert(
                    alias.trim().to_owned(),
                    ImportKind::Namespace,
                    &module_hint,
                    &raw_module,
                );
            }
            _ => {}
        }
    }
}

fn extract_python_from_import(ctx: &mut ImportCollector<'_>, node: Node<'_>) {
    let Some(module_node) = node.child_by_field_name("module_name") else {
        return;
    };
    let Some(raw_module) = node_text(module_node, ctx.file) else {
        return;
    };
    let raw_module = raw_module
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>();
    let module_hint = normalize_python_module_hint(ctx.parent, &raw_module);
    let module_id = module_node.id();

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.id() == module_id {
            continue;
        }
        if let Some((local, exported)) = extract_python_from_binding(child, ctx.file) {
            ctx.insert(
                local,
                ImportKind::Named {
                    exported_name: exported,
                },
                &module_hint,
                &raw_module,
            );
        }
    }
}

fn is_type_only_import(node: Node<'_>, file: &ParsedSourceFile) -> bool {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.is_named() {
            break;
        }
        if node_text(child, file).as_deref() == Some("type") {
            return true;
        }
    }
    false
}

fn require_call_specifier(node: Node<'_>, file: &ParsedSourceFile) -> Option<String> {
    if node.kind() != "call_expression" {
        return None;
    }
    let callee = node.child_by_field_name("function")?;
    if callee.kind() != NODE_IDENTIFIER || node_text(callee, file).as_deref() != Some("require") {
        return None;
    }
    let arguments = node.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let args = arguments.named_children(&mut cursor).collect::<Vec<_>>();
    (args.len() == 1)
        .then(|| unquote_string(args[0], file))
        .flatten()
}

fn extract_require_object_binding(
    prop: Node<'_>,
    file: &ParsedSourceFile,
) -> Option<(String, String)> {
    match prop.kind() {
        "shorthand_property_identifier_pattern" => {
            node_text(prop, file).map(|name| (name.clone(), name))
        }
        "pair_pattern" => {
            let key = prop
                .child_by_field_name("key")
                .and_then(|k| node_text(k, file))?;
            let val = prop.child_by_field_name("value").map(|v| {
                if v.kind() == "assignment_pattern" {
                    v.child_by_field_name("left").unwrap_or(v)
                } else {
                    v
                }
            })?;
            (val.kind() == NODE_IDENTIFIER)
                .then(|| node_text(val, file).map(|local| (local, key)))
                .flatten()
        }
        "object_assignment_pattern" => prop
            .child_by_field_name("left")
            .and_then(|left| node_text(left, file))
            .map(|name| (name.clone(), name)),
        _ => None,
    }
}

fn extract_python_from_binding(
    child: Node<'_>,
    file: &ParsedSourceFile,
) -> Option<(String, String)> {
    match child.kind() {
        "dotted_name" => node_text(child, file).map(|name| {
            let trimmed = name.trim().to_owned();
            (trimmed.clone(), trimmed)
        }),
        "aliased_import" => {
            let exported = child
                .child_by_field_name("name")
                .and_then(|n| node_text(n, file))?;
            let alias = child
                .child_by_field_name("alias")
                .and_then(|n| node_text(n, file))?;
            Some((alias.trim().to_owned(), exported.trim().to_owned()))
        }
        _ => None,
    }
}

fn unquote_string(node: Node<'_>, file: &ParsedSourceFile) -> Option<String> {
    let raw = node_text(node, file)?;
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('\'') && trimmed.ends_with('\''))
            || (trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('`') && trimmed.ends_with('`')))
    {
        Some(trimmed[1..trimmed.len() - 1].to_owned())
    } else {
        None
    }
}

fn normalize_module_hint(parent: &Path, raw: &str) -> String {
    let raw = raw
        .trim()
        .trim_end_matches(';')
        .trim_matches(|character| character == '\'' || character == '"');
    if raw.starts_with('.') {
        normalize_relative_path(&parent.join(raw))
    } else {
        normalize_relative_path(Path::new(raw))
    }
}

fn normalize_python_module_hint(parent: &Path, raw: &str) -> String {
    let dots = raw.bytes().take_while(|&byte| byte == b'.').count();
    if dots > 0 {
        let rest = &raw[dots..];
        let mut base = parent.to_path_buf();
        for _ in 1..dots {
            if !base.pop() {
                break;
            }
        }
        for segment in rest.split('.').filter(|segment| !segment.is_empty()) {
            base.push(segment);
        }
        normalize_relative_path(&base)
    } else {
        normalize_relative_path(&PathBuf::from(raw.replace('.', "/")))
    }
}

fn normalize_relative_path(path: &Path) -> String {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::RootDir | Component::Prefix(_) => {}
        }
    }
    parts.join("/")
}

pub(super) fn module_matches(module: &str, hint: &str) -> bool {
    fn canonical_module(value: &str) -> &str {
        let stripped = value
            .strip_suffix(".js")
            .or_else(|| value.strip_suffix(".mjs"))
            .or_else(|| value.strip_suffix(".cjs"))
            .or_else(|| value.strip_suffix(".ts"))
            .or_else(|| value.strip_suffix(".mts"))
            .or_else(|| value.strip_suffix(".cts"))
            .or_else(|| value.strip_suffix(".tsx"))
            .or_else(|| value.strip_suffix(".jsx"))
            .or_else(|| value.strip_suffix(".py"))
            .unwrap_or(value);
        stripped
            .strip_suffix("/__init__")
            .or_else(|| stripped.strip_suffix("/index"))
            .unwrap_or(stripped)
    }
    let module = canonical_module(module);
    let hint = canonical_module(hint);
    !hint.is_empty() && (module == hint || module.ends_with(&format!("/{hint}")))
}
