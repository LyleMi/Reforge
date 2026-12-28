mod analysis;
mod calls;
mod closures;
mod control;
mod expressions;
mod imports;
mod method_calls;
mod resolution;
mod state;
mod stdlib;
mod type_inference;
mod types;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;
use crate::lang::{LanguageFamily, has_rust_cfg_test_attribute};
use crate::model::{FlowLocation, FlowNodeKind};

use super::NODE_IDENTIFIER;
use super::is_test_path;
use super::model::{FlowGraph, FunctionRecord, NodeId};
use imports::index_use;
use resolution::{file_module, parse_cargo_crate_name, resolution_key, stable_path};
use types::{
    ImplContext, RustIndex, extract_simple_type_name, function_symbol, impl_context, index_struct,
    is_exact_parameter_pattern, pattern_bindings,
};

pub(super) type ScopeMap = BTreeMap<String, Vec<NodeId>>;
pub(super) type TypeScopeMap = BTreeMap<String, String>;
pub(super) type ClosureScopeMap = BTreeMap<String, (usize, usize)>;

struct AnalyzerInit<'a> {
    file: &'a ParsedSourceFile,
    rust_index: &'a RustIndex,
    function_index: usize,
    enclosing_impl: Option<ImplContext>,
    stable_path: String,
}

struct FunctionAnalyzer<'a> {
    file: &'a ParsedSourceFile,
    graph: &'a mut FlowGraph,
    rust_index: &'a RustIndex,
    function_index: usize,
    enclosing_impl: Option<ImplContext>,
    scopes: Vec<ScopeMap>,
    binding_types: Vec<TypeScopeMap>,
    local_closures: Vec<ClosureScopeMap>,
    ordinal: usize,
    stable_path: String,
}

pub(super) struct RustFileContext<'a> {
    pub stable_path: &'a str,
    pub file: &'a ParsedSourceFile,
    pub crate_key: &'a str,
}

struct IndexState<'a> {
    graph: &'a mut FlowGraph,
    rust_index: &'a mut RustIndex,
}

struct IndexedParameters {
    nodes: Vec<NodeId>,
    groups: Vec<Vec<NodeId>>,
    groups_exact: Vec<bool>,
    param_types: BTreeMap<String, String>,
}

struct FunctionHeader<'a> {
    module: &'a str,
    symbol: &'a str,
    self_type: Option<&'a str>,
}

pub(super) fn build_graph(root: &Path, parsed_sources: &[ParsedSourceFile]) -> FlowGraph {
    let mut files = parsed_sources
        .iter()
        .filter(|file| file.family == LanguageFamily::Rust && !is_test_path(root, &file.file.path))
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.file.display_path.cmp(&right.file.display_path));

    let mut graph = FlowGraph::default();
    let mut rust_index = RustIndex::default();
    let mut crate_name_cache = BTreeMap::<PathBuf, Option<String>>::new();
    let indexed_files = files
        .into_iter()
        .map(|file| {
            let module = file_module(root, &file.file.path);
            let crate_name = crate_name_cache
                .entry(module.crate_root.clone())
                .or_insert_with(|| parse_cargo_crate_name(&module.crate_root))
                .clone();
            if let Some(name) = crate_name {
                let keys = rust_index.workspace_crates.entry(name).or_default();
                if !keys.contains(&module.crate_key) {
                    keys.push(module.crate_key.clone());
                }
            }
            let stable = stable_path(root, &file.file.path);
            (file, module, stable)
        })
        .collect::<Vec<_>>();
    {
        let mut state = IndexState {
            graph: &mut graph,
            rust_index: &mut rust_index,
        };
        for (file, module, stable) in &indexed_files {
            let context = RustFileContext {
                stable_path: stable,
                file,
                crate_key: &module.crate_key,
            };
            index_items(&context, file.tree.root_node(), &module.symbol, &mut state);
        }
    }
    for (file, module, stable) in &indexed_files {
        let context = RustFileContext {
            stable_path: stable,
            file,
            crate_key: &module.crate_key,
        };
        analyze_items(
            &context,
            file.tree.root_node(),
            &module.symbol,
            &mut graph,
            &rust_index,
        );
    }
    graph
}

fn index_items(
    context: &RustFileContext<'_>,
    container: Node<'_>,
    module: &str,
    state: &mut IndexState<'_>,
) {
    let mut cursor = container.walk();
    for node in container.named_children(&mut cursor) {
        if has_rust_cfg_test_attribute(node, &context.file.file.source) {
            continue;
        }
        match node.kind() {
            "function_item" => index_function(context, node, module, None, state),
            "impl_item" => index_impl(context, node, module, state),
            "struct_item" => index_struct(context, node, state.rust_index),
            "mod_item" => index_mod_item(context, node, module, state),
            "use_declaration" => index_use(context, node, module, state.graph, state.rust_index),
            _ => {}
        }
    }
}

fn index_mod_item(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    module: &str,
    state: &mut IndexState<'_>,
) {
    let Some(name) = node
        .child_by_field_name("name")
        .and_then(|name| text(name, context.file))
    else {
        return;
    };
    if let Some(body) = node.child_by_field_name("body") {
        index_items(context, body, &format!("{module}::{name}"), state);
    }
}

fn index_impl(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    module: &str,
    state: &mut IndexState<'_>,
) {
    let Some(impl_ctx) = impl_context(node, module, context.file) else {
        return;
    };
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if child.kind() == "function_item"
            && !has_rust_cfg_test_attribute(child, &context.file.file.source)
        {
            index_function(context, child, module, Some(&impl_ctx), state);
        }
    }
}

fn index_function(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    module: &str,
    impl_ctx: Option<&ImplContext>,
    state: &mut IndexState<'_>,
) {
    let Some(name) = node
        .child_by_field_name("name")
        .and_then(|name| text(name, context.file))
    else {
        return;
    };
    let symbol = function_symbol(module, impl_ctx, &name);
    let function_index = state.graph.functions.len();
    let header = FunctionHeader {
        module,
        symbol: &symbol,
        self_type: impl_ctx.map(|ctx| ctx.short_type.as_str()),
    };
    let parameters = index_parameters(context, node, &header, state.graph);
    let return_node = add_return_location(context, node, &header, state.graph);
    let arity = parameters.groups.len();
    state.graph.functions.push(FunctionRecord {
        symbol: symbol.clone(),
        public: has_visibility_modifier(node),
        default_export: false,
        owner: None,
        crate_key: context.crate_key.to_string(),
        module: module.to_string(),
        start_byte: node.start_byte(),
        end_byte: node.end_byte(),
        parameter_nodes: parameters.nodes,
        parameter_groups: parameters.groups,
        parameter_groups_exact: parameters.groups_exact,
        min_arity: arity,
        variadic: false,
        return_node,
    });
    state
        .graph
        .functions_by_symbol
        .entry(resolution_key(context.crate_key, &symbol))
        .or_default()
        .push(function_index);
    record_function_metadata(
        context,
        node,
        (&name, impl_ctx),
        (function_index, parameters.param_types),
        state.rust_index,
    );
}

fn add_return_location(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    header: &FunctionHeader<'_>,
    graph: &mut FlowGraph,
) -> NodeId {
    add_location(
        graph,
        FlowLocation {
            id: format!("flow:{}:{}:return", context.stable_path, header.symbol),
            kind: FlowNodeKind::Return,
            language: "rust".into(),
            path: context.file.file.display_path.clone(),
            line: node.start_position().row + 1,
            function: header.symbol.to_string(),
            module: header.module.to_string(),
            name: "return".into(),
        },
    )
}

fn record_function_metadata(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    identity: (&str, Option<&ImplContext>),
    indexed: (usize, BTreeMap<String, String>),
    rust_index: &mut RustIndex,
) {
    let (name, impl_ctx) = identity;
    let (function_index, param_types) = indexed;
    let self_type = impl_ctx.map(|ctx| ctx.short_type.as_str());
    if !param_types.is_empty() {
        rust_index
            .function_param_types
            .insert(function_index, param_types);
    }
    if let Some(return_type) = node
        .child_by_field_name("return_type")
        .and_then(|ty| extract_simple_type_name(ty, context.file, self_type))
    {
        rust_index
            .function_return_types
            .insert(function_index, return_type);
    }
    if let Some(ctx) = impl_ctx {
        rust_index.register_method(context.crate_key, ctx, name, function_index);
    }
}

fn has_visibility_modifier(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|child| child.kind() == "visibility_modifier")
}

struct ParameterIndexer<'a> {
    context: &'a RustFileContext<'a>,
    header: &'a FunctionHeader<'a>,
    stable: String,
    output: IndexedParameters,
    graph: &'a mut FlowGraph,
}

impl ParameterIndexer<'_> {
    fn index_self(&mut self, parameter: Node<'_>) {
        let ordinal = self.output.nodes.len();
        let parameter_node = add_location(
            self.graph,
            FlowLocation {
                id: format!(
                    "flow:{}:{}:param-{ordinal}",
                    self.stable, self.header.symbol
                ),
                kind: FlowNodeKind::Parameter,
                language: "rust".into(),
                path: self.context.file.file.display_path.clone(),
                line: parameter.start_position().row + 1,
                function: self.header.symbol.to_string(),
                module: self.header.module.to_string(),
                name: "self".into(),
            },
        );
        self.output.nodes.push(parameter_node);
        self.output.groups.push(vec![parameter_node]);
        self.output.groups_exact.push(true);
        if let Some(ty) = self.header.self_type {
            self.output.param_types.insert("self".into(), ty.to_owned());
        }
    }

    fn index_typed(&mut self, parameter: Node<'_>) {
        let Some(pattern) = parameter.child_by_field_name("pattern") else {
            return;
        };
        let param_type = parameter
            .child_by_field_name("type")
            .and_then(|ty| extract_simple_type_name(ty, self.context.file, self.header.self_type));
        let bindings = pattern_bindings(pattern, self.context.file);
        let single_binding = bindings.len() == 1;
        let mut group = Vec::new();
        for (binding, binding_line) in bindings {
            let ordinal = self.output.nodes.len();
            if single_binding && let Some(ty) = &param_type {
                self.output.param_types.insert(binding.clone(), ty.clone());
            }
            let parameter_node = add_location(
                self.graph,
                FlowLocation {
                    id: format!(
                        "flow:{}:{}:param-{ordinal}",
                        self.stable, self.header.symbol
                    ),
                    kind: FlowNodeKind::Parameter,
                    language: "rust".into(),
                    path: self.context.file.file.display_path.clone(),
                    line: binding_line,
                    function: self.header.symbol.to_string(),
                    module: self.header.module.to_string(),
                    name: binding,
                },
            );
            self.output.nodes.push(parameter_node);
            group.push(parameter_node);
        }
        self.output.groups.push(group);
        self.output
            .groups_exact
            .push(is_exact_parameter_pattern(pattern));
    }
}

fn index_parameters(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    header: &FunctionHeader<'_>,
    graph: &mut FlowGraph,
) -> IndexedParameters {
    let mut indexer = ParameterIndexer {
        context,
        header,
        stable: context.stable_path.to_owned(),
        output: IndexedParameters {
            nodes: Vec::new(),
            groups: Vec::new(),
            groups_exact: Vec::new(),
            param_types: BTreeMap::new(),
        },
        graph,
    };
    let Some(parameters) = node.child_by_field_name("parameters") else {
        return indexer.output;
    };
    let mut cursor = parameters.walk();
    for parameter in parameters.named_children(&mut cursor) {
        match parameter.kind() {
            "self_parameter" => indexer.index_self(parameter),
            "parameter" => indexer.index_typed(parameter),
            _ => {}
        }
    }
    indexer.output
}

fn analyze_items(
    context: &RustFileContext<'_>,
    container: Node<'_>,
    module: &str,
    graph: &mut FlowGraph,
    rust_index: &RustIndex,
) {
    let mut cursor = container.walk();
    for node in container.named_children(&mut cursor) {
        if has_rust_cfg_test_attribute(node, &context.file.file.source) {
            continue;
        }
        match node.kind() {
            "function_item" => analyze_function(context, node, (module, None), graph, rust_index),
            "impl_item" => analyze_impl(context, node, module, graph, rust_index),
            "mod_item" => analyze_mod_item(context, node, module, graph, rust_index),
            _ => {}
        }
    }
}

fn analyze_impl(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    module: &str,
    graph: &mut FlowGraph,
    rust_index: &RustIndex,
) {
    let Some(impl_ctx) = impl_context(node, module, context.file) else {
        return;
    };
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if child.kind() == "function_item"
            && !has_rust_cfg_test_attribute(child, &context.file.file.source)
        {
            analyze_function(context, child, (module, Some(&impl_ctx)), graph, rust_index);
        }
    }
}

fn analyze_mod_item(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    module: &str,
    graph: &mut FlowGraph,
    rust_index: &RustIndex,
) {
    let Some(name) = node
        .child_by_field_name("name")
        .and_then(|name| text(name, context.file))
    else {
        return;
    };
    if let Some(body) = node.child_by_field_name("body") {
        analyze_items(
            context,
            body,
            &format!("{module}::{name}"),
            graph,
            rust_index,
        );
    }
}

fn analyze_function(
    context: &RustFileContext<'_>,
    node: Node<'_>,
    scope: (&str, Option<&ImplContext>),
    graph: &mut FlowGraph,
    rust_index: &RustIndex,
) {
    let (module, impl_ctx) = scope;
    let Some(name) = node
        .child_by_field_name("name")
        .and_then(|name| text(name, context.file))
    else {
        return;
    };
    let symbol = function_symbol(module, impl_ctx, &name);
    let Some(function_index) = graph
        .functions_by_symbol
        .get(&resolution_key(context.crate_key, &symbol))
        .and_then(|indices| {
            indices.iter().copied().find(|index| {
                graph.functions[*index].start_byte == node.start_byte()
                    && graph.functions[*index].end_byte == node.end_byte()
            })
        })
    else {
        return;
    };
    let mut analyzer = FunctionAnalyzer::new(
        AnalyzerInit {
            file: context.file,
            rust_index,
            function_index,
            enclosing_impl: impl_ctx.cloned(),
            stable_path: context.stable_path.to_owned(),
        },
        graph,
    );
    analyzer.seed_parameters();
    if let Some(body) = node.child_by_field_name("body") {
        let sources = analyzer.process_block(body, true);
        analyzer.connect_return(sources, body.end_position().row + 1);
    }
}

fn add_location(graph: &mut FlowGraph, location: FlowLocation) -> NodeId {
    let id = graph.nodes.len();
    graph.nodes.push(location);
    id
}

pub(super) fn contains_binding_use(
    node: Node<'_>,
    file: &ParsedSourceFile,
    scopes: &[ScopeMap],
) -> bool {
    if node.kind() == NODE_IDENTIFIER {
        return text(node, file)
            .is_some_and(|name| scopes.iter().rev().any(|scope| scope.contains_key(&name)));
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| contains_binding_use(child, file, scopes))
}

pub(super) fn is_literal(kind: &str) -> bool {
    kind.ends_with("literal")
        || matches!(
            kind,
            "integer_literal"
                | "float_literal"
                | "char_literal"
                | "string_literal"
                | "raw_string_literal"
                | "boolean_literal"
                | "unit_expression"
        )
}

pub(super) struct ResolvedCallSite {
    pub target: String,
    pub target_index: usize,
    pub line: usize,
    pub call_ordinal: usize,
}

pub(super) fn unwrap_parens(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "parenthesized_expression" {
        if let Some(inner) = node.named_child(0) {
            node = inner;
        } else {
            break;
        }
    }
    node
}

pub(super) fn dedup(mut nodes: Vec<NodeId>) -> Vec<NodeId> {
    nodes.sort_unstable();
    nodes.dedup();
    nodes
}

pub(super) fn text(node: Node<'_>, file: &ParsedSourceFile) -> Option<String> {
    node.utf8_text(file.file.source.as_bytes())
        .ok()
        .map(ToString::to_string)
}
