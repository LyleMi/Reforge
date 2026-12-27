use std::collections::BTreeMap;

use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;

use super::super::NODE_IDENTIFIER;
use super::imports::clean_rust_path;
use super::resolution::canonical_path;
use super::{RustFileContext, is_literal, text};

#[derive(Debug, Clone)]
pub(super) struct ImplContext {
    pub prefix: String,
    pub short_type: String,
    pub trait_name: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct RustIndex {
    pub inherent_methods_by_type: BTreeMap<(String, String, String), Vec<usize>>,
    pub trait_methods_by_type: BTreeMap<(String, String, String), Vec<usize>>,
    pub struct_field_types: BTreeMap<(String, String, String), String>,
    pub function_return_types: BTreeMap<usize, String>,
    pub function_param_types: BTreeMap<usize, BTreeMap<String, String>>,
    pub glob_imports: BTreeMap<String, Vec<String>>,
}

impl RustIndex {
    pub(super) fn register_method(
        &mut self,
        crate_key: &str,
        impl_ctx: &ImplContext,
        name: &str,
        function_index: usize,
    ) {
        let key = (
            crate_key.to_owned(),
            impl_ctx.short_type.clone(),
            name.to_owned(),
        );
        if impl_ctx.trait_name.is_some() {
            self.trait_methods_by_type
                .entry(key)
                .or_default()
                .push(function_index);
        } else {
            self.inherent_methods_by_type
                .entry(key)
                .or_default()
                .push(function_index);
        }
    }
}

pub(super) fn index_struct(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    rust_index: &mut RustIndex,
) {
    let Some(struct_name) = node
        .child_by_field_name("name")
        .and_then(|name| text(name, context.file))
    else {
        return;
    };
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    let mut cursor = body.walk();
    for field in body.named_children(&mut cursor) {
        if field.kind() != "field_declaration" {
            continue;
        }
        let Some(field_name) = field
            .child_by_field_name("name")
            .and_then(|name| text(name, context.file))
        else {
            continue;
        };
        if let Some(field_type) = field
            .child_by_field_name("type")
            .and_then(|ty| extract_simple_type_name(ty, context.file, Some(&struct_name)))
        {
            rust_index.struct_field_types.insert(
                (context.crate_key.to_owned(), struct_name.clone(), field_name),
                field_type,
            );
        }
    }
}

pub(super) fn impl_context(
    node: Node<'_>,
    module: &str,
    file: &ParsedSourceFile,
) -> Option<ImplContext> {
    let type_node = node.child_by_field_name("type")?;
    let raw_type_path = extract_type_path(type_node, file)?;
    let short_type = raw_type_path
        .rsplit("::")
        .next()
        .unwrap_or(&raw_type_path)
        .to_string();
    let prefix = canonical_path(&raw_type_path, module);
    let trait_name = node
        .child_by_field_name("trait")
        .and_then(|trait_node| extract_simple_type_name(trait_node, file, None));
    Some(ImplContext {
        prefix,
        short_type,
        trait_name,
    })
}

pub(super) fn function_symbol(
    module: &str,
    impl_ctx: Option<&ImplContext>,
    name: &str,
) -> String {
    match impl_ctx {
        Some(ctx) => match &ctx.trait_name {
            Some(trait_name) => format!("{}::<{trait_name}>::{name}", ctx.prefix),
            None => format!("{}::{name}", ctx.prefix),
        },
        None => format!("{module}::{name}"),
    }
}

pub(super) fn extract_type_path(node: Node<'_>, file: &ParsedSourceFile) -> Option<String> {
    match node.kind() {
        "type_identifier" | "primitive_type" => text(node, file),
        "generic_type" | "reference_type" | "pointer_type" => node
            .child_by_field_name("type")
            .and_then(|inner| extract_type_path(inner, file)),
        "scoped_type_identifier" => {
            let name = node
                .child_by_field_name("name")
                .and_then(|name| text(name, file))?;
            match node
                .child_by_field_name("path")
                .and_then(|path| clean_rust_path(path, file))
            {
                Some(path) => Some(format!("{path}::{name}")),
                None => Some(name),
            }
        }
        _ => None,
    }
}

pub(super) fn extract_simple_type_name(
    node: Node<'_>,
    file: &ParsedSourceFile,
    self_type: Option<&str>,
) -> Option<String> {
    match node.kind() {
        "type_identifier" | "primitive_type" => {
            let name = text(node, file)?;
            if name == "Self" {
                self_type.map(str::to_owned)
            } else {
                Some(name)
            }
        }
        "reference_type" | "pointer_type" => node
            .child_by_field_name("type")
            .and_then(|inner| extract_simple_type_name(inner, file, self_type)),
        "scoped_type_identifier" => node
            .child_by_field_name("name")
            .and_then(|name| text(name, file)),
        "generic_type" => extract_generic_type_name(node, file, self_type),
        _ => None,
    }
}

fn extract_generic_type_name(
    node: Node<'_>,
    file: &ParsedSourceFile,
    self_type: Option<&str>,
) -> Option<String> {
    let outer = node
        .child_by_field_name("type")
        .and_then(|inner| extract_simple_type_name(inner, file, self_type))?;
    if !matches!(
        outer.as_str(),
        "Box" | "Arc" | "Rc" | "Ref" | "RefMut" | "MutexGuard"
    ) {
        return Some(outer);
    }
    let Some(args) = node.child_by_field_name("type_arguments") else {
        return Some(outer);
    };
    let mut cursor = args.walk();
    for arg in args.named_children(&mut cursor) {
        if arg.kind() != "lifetime"
            && let Some(inner) = extract_simple_type_name(arg, file, self_type)
        {
            return Some(inner);
        }
    }
    Some(outer)
}

pub(super) fn pattern_bindings(pattern: Node<'_>, file: &ParsedSourceFile) -> Vec<(String, usize)> {
    let mut bindings = Vec::new();
    collect_pattern_bindings(pattern, file, &mut bindings);
    bindings
}

pub(super) fn is_exact_parameter_pattern(pattern: Node<'_>) -> bool {
    match pattern.kind() {
        NODE_IDENTIFIER => true,
        "mutable_pattern" | "reference_pattern" => pattern
            .named_child(0)
            .is_some_and(is_exact_parameter_pattern),
        _ => false,
    }
}

fn collect_pattern_bindings(
    node: Node<'_>,
    file: &ParsedSourceFile,
    bindings: &mut Vec<(String, usize)>,
) {
    match node.kind() {
        NODE_IDENTIFIER | "shorthand_field_identifier" => {
            if let Some(name) = text(node, file)
                && name != "_"
            {
                bindings.push((name, node.start_position().row + 1));
            }
            return;
        }
        "scoped_identifier"
        | "type_identifier"
        | "scoped_type_identifier"
        | "const_block"
        | "range_pattern"
        | "wildcard_pattern" => return,
        kind if is_literal(kind) => return,
        _ => {}
    }
    let skip_type = matches!(node.kind(), "tuple_struct_pattern" | "struct_pattern")
        .then(|| node.child_by_field_name("type"))
        .flatten()
        .map(|child| child.id());
    let skip_condition = (node.kind() == "match_pattern")
        .then(|| node.child_by_field_name("condition"))
        .flatten()
        .map(|child| child.id());
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let child_id = child.id();
        if skip_type == Some(child_id) || skip_condition == Some(child_id) {
            continue;
        }
        collect_pattern_bindings(child, file, bindings);
    }
}
