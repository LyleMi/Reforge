use super::*;

pub(super) enum MemberTarget {
    Resolved {
        target_name: String,
        target_index: usize,
        receiver_sources: Option<Vec<NodeId>>,
    },
    Unresolved {
        canonical_target: String,
        raw_target: String,
        receiver_sources: Vec<NodeId>,
        reason: String,
    },
}

pub(super) fn resolve_member_target(
    analyzer: &mut DynamicAnalyzer<'_>,
    member: Node<'_>,
) -> MemberTarget {
    let lang = language(analyzer.file);
    let Some(object_node) = member
        .child_by_field_name("object")
        .or_else(|| member.child_by_field_name("value"))
    else {
        return unresolved_member(String::new(), String::new(), Vec::new(), lang);
    };
    let Some(property_name) = member
        .child_by_field_name("property")
        .or_else(|| member.child_by_field_name("attribute"))
        .and_then(|prop| node_text(prop, analyzer.file))
    else {
        let receiver_sources = analyzer.eval_expr(object_node);
        return unresolved_member(String::new(), String::new(), receiver_sources, lang);
    };

    if analyzer.file.family == LanguageFamily::JavaScriptTypeScript
        && object_node.kind() == "this"
    {
        return resolve_this_method(analyzer, lang, &property_name);
    }
    if analyzer.file.family == LanguageFamily::Python
        && object_node.kind() == NODE_IDENTIFIER
        && matches!(
            node_text(object_node, analyzer.file).as_deref(),
            Some("self" | "cls")
        )
    {
        let receiver_name = node_text(object_node, analyzer.file).unwrap_or_default();
        return resolve_python_self_method(analyzer, lang, &receiver_name, &property_name);
    }
    if let Some(receiver_chain) = dotted_receiver_chain(object_node, analyzer.file)
        && analyzer.imports.contains_key(&receiver_chain)
    {
        return resolve_imported_module_call(analyzer, lang, &receiver_chain, &property_name);
    }
    let receiver_sources = analyzer.eval_expr(object_node);
    let raw_target = dotted_receiver_chain(object_node, analyzer.file)
        .map(|chain| format!("{chain}.{property_name}"))
        .unwrap_or_else(|| property_name.clone());
    unresolved_member(raw_target.clone(), raw_target, receiver_sources, lang)
}

fn resolve_this_method(
    analyzer: &DynamicAnalyzer<'_>,
    lang: &str,
    property_name: &str,
) -> MemberTarget {
    if let Some(class_name) = analyzer.enclosing_class {
        let current_module = &analyzer.graph.functions[analyzer.function_index].module;
        let matches =
            analyzer
                .lookup
                .by_class_method(lang, current_module, class_name, property_name);
        if matches.len() == 1 {
            return MemberTarget::Resolved {
                target_name: format!("this.{property_name}"),
                target_index: matches[0],
                receiver_sources: None,
            };
        }
    }
    MemberTarget::Unresolved {
        canonical_target: format!("this.{property_name}"),
        raw_target: format!("this.{property_name}"),
        receiver_sources: Vec::new(),
        reason: format!("unresolved {lang} method this.{property_name}"),
    }
}

fn resolve_python_self_method(
    analyzer: &DynamicAnalyzer<'_>,
    lang: &str,
    receiver_name: &str,
    property_name: &str,
) -> MemberTarget {
    let receiver_sources = analyzer.resolve_binding(receiver_name);
    if let Some(class_name) = analyzer.enclosing_class {
        let current_module = &analyzer.graph.functions[analyzer.function_index].module;
        let matches =
            analyzer
                .lookup
                .by_class_method(lang, current_module, class_name, property_name);
        if matches.len() == 1 {
            return MemberTarget::Resolved {
                target_name: format!("{receiver_name}.{property_name}"),
                target_index: matches[0],
                receiver_sources: Some(receiver_sources),
            };
        }
    }
    MemberTarget::Unresolved {
        canonical_target: format!("{receiver_name}.{property_name}"),
        raw_target: format!("{receiver_name}.{property_name}"),
        receiver_sources,
        reason: format!("unresolved {lang} method {receiver_name}.{property_name}"),
    }
}

fn resolve_imported_module_call(
    analyzer: &DynamicAnalyzer<'_>,
    lang: &str,
    receiver_chain: &str,
    property_name: &str,
) -> MemberTarget {
    let import = &analyzer.imports[receiver_chain];
    let target_hint = match &import.kind {
        ImportKind::Namespace | ImportKind::DefaultOrNamespace => import.module_hint.clone(),
        ImportKind::Named { exported_name } => {
            if import.module_hint.is_empty() {
                exported_name.clone()
            } else {
                format!("{}/{exported_name}", import.module_hint)
            }
        }
    };
    let matches = analyzer.find_exported_in_module(lang, &target_hint, property_name);
    if matches.len() == 1 {
        return MemberTarget::Resolved {
            target_name: format!("{receiver_chain}.{property_name}"),
            target_index: matches[0],
            receiver_sources: None,
        };
    }
    let raw_prefix = match &import.kind {
        ImportKind::Named { exported_name } => {
            if import.raw_module.is_empty() || import.raw_module.starts_with('.') {
                exported_name.clone()
            } else {
                format!("{}.{exported_name}", import.raw_module)
            }
        }
        _ => import.raw_module.clone(),
    };
    let status = if matches.is_empty() {
        "unresolved"
    } else {
        "ambiguous"
    };
    MemberTarget::Unresolved {
        canonical_target: format!("{raw_prefix}.{property_name}"),
        raw_target: format!("{receiver_chain}.{property_name}"),
        receiver_sources: Vec::new(),
        reason: format!("{status} {lang} module call target {receiver_chain}.{property_name}"),
    }
}

fn unresolved_member(
    canonical_target: String,
    raw_target: String,
    receiver_sources: Vec<NodeId>,
    lang: &str,
) -> MemberTarget {
    MemberTarget::Unresolved {
        canonical_target,
        raw_target,
        receiver_sources,
        reason: format!("unsupported {lang} method or dynamic call"),
    }
}

fn dotted_receiver_chain(node: Node<'_>, file: &ParsedSourceFile) -> Option<String> {
    match node.kind() {
        NODE_IDENTIFIER => node_text(node, file),
        "member_expression" | "attribute" => {
            let object = node
                .child_by_field_name("object")
                .or_else(|| node.child_by_field_name("value"))?;
            let property = node
                .child_by_field_name("property")
                .or_else(|| node.child_by_field_name("attribute"))?;
            let head = dotted_receiver_chain(object, file)?;
            let tail = node_text(property, file)?;
            Some(format!("{head}.{tail}"))
        }
        _ => None,
    }
}
