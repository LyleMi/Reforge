use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;
use crate::lang::{JAVASCRIPT_LANGUAGE, LanguageFamily, TYPESCRIPT_LANGUAGE};
use crate::model::{FlowEdgeKind, FlowLocation, FlowNodeKind, FlowResolution};

use super::NODE_IDENTIFIER;
use super::is_test_path;
use super::model::{CallTransition, ExternalCallSite, FlowEdge, FlowGraph, FunctionRecord, NodeId};

mod accessors;
use accessors::*;
mod call_binding;
mod calls;
mod control;
mod exports;
mod expressions;
mod imports;
use imports::{module_matches, static_imports};
mod index;
use index::{DynamicFunctionIndex, FunctionIndexer, IndexTarget};
mod member_calls;
mod params;

type ScopeMap = BTreeMap<String, Vec<NodeId>>;

#[derive(Debug, Clone)]
struct IndexedFunction {
    file_index: usize,
    function_index: usize,
    id_prefix: String,
    enclosing_class: Option<String>,
    node_start: usize,
    node_end: usize,
    node_kind: String,
    body_start: usize,
    body_end: usize,
    body_kind: String,
}

#[derive(Debug, Clone)]
enum ImportKind {
    Named { exported_name: String },
    DefaultOrNamespace,
    Namespace,
}

#[derive(Debug, Clone)]
struct ImportTarget {
    kind: ImportKind,
    module_hint: String,
    raw_module: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindingKind {
    Lexical,
    FunctionVar,
    Assign,
}

pub(super) fn extend_graph(
    root: &Path,
    parsed_sources: &[ParsedSourceFile],
    graph: &mut FlowGraph,
    family: LanguageFamily,
) {
    let files = parsed_sources
        .iter()
        .enumerate()
        .filter(|(_, file)| file.family == family && !is_test_path(root, &file.file.path))
        .collect::<Vec<_>>();
    let mut indexed = Vec::new();
    let mut lookup = DynamicFunctionIndex::default();
    let mut imports_by_file = BTreeMap::new();
    for (file_index, file) in &files {
        imports_by_file.insert(*file_index, static_imports(root, file));
        let mut target = IndexTarget {
            graph,
            indexed: &mut indexed,
            lookup: &mut lookup,
        };
        FunctionIndexer::new(root, *file_index, file, &mut target).index(file.tree.root_node());
    }
    let empty_imports = BTreeMap::new();
    for function in indexed {
        let file = &parsed_sources[function.file_index];
        let Some(node) = find_node(
            file.tree.root_node(),
            function.node_start,
            function.node_end,
            &function.node_kind,
        ) else {
            continue;
        };
        let imports = imports_by_file
            .get(&function.file_index)
            .unwrap_or(&empty_imports);
        analyze_function(
            FunctionAnalysis {
                root,
                file,
                function_node: node,
                body_start: function.body_start,
                body_end: function.body_end,
                body_kind: &function.body_kind,
                function_index: function.function_index,
                id_prefix: &function.id_prefix,
                enclosing_class: function.enclosing_class.as_deref(),
                imports,
                lookup: &lookup,
            },
            graph,
        );
    }
}

struct FunctionAnalysis<'source, 'tree> {
    root: &'source Path,
    file: &'source ParsedSourceFile,
    function_node: Node<'tree>,
    body_start: usize,
    body_end: usize,
    body_kind: &'source str,
    function_index: usize,
    id_prefix: &'source str,
    enclosing_class: Option<&'source str>,
    imports: &'source BTreeMap<String, ImportTarget>,
    lookup: &'source DynamicFunctionIndex,
}

fn analyze_function(input: FunctionAnalysis<'_, '_>, graph: &mut FlowGraph) {
    let Some(body) = find_node(
        input.function_node,
        input.body_start,
        input.body_end,
        input.body_kind,
    ) else {
        return;
    };
    let mut analyzer = DynamicAnalyzer {
        root: input.root,
        file: input.file,
        graph,
        function_index: input.function_index,
        id_prefix: input.id_prefix,
        enclosing_class: input.enclosing_class,
        scopes: vec![BTreeMap::new()],
        imports: input.imports,
        lookup: input.lookup,
        ordinal: 0,
    };
    for parameter in analyzer.graph.functions[input.function_index]
        .parameter_nodes
        .clone()
    {
        let name = analyzer.graph.nodes[parameter].name.clone();
        analyzer.scopes[0].insert(name, vec![parameter]);
    }
    if matches!(body.kind(), "statement_block" | "block") {
        analyzer.process_children(body);
    } else {
        let sources = analyzer.eval_expr(body);
        analyzer.connect_return(&sources, body.end_position().row + 1);
    }
}

struct DynamicAnalyzer<'a> {
    root: &'a Path,
    file: &'a ParsedSourceFile,
    graph: &'a mut FlowGraph,
    function_index: usize,
    id_prefix: &'a str,
    enclosing_class: Option<&'a str>,
    scopes: Vec<ScopeMap>,
    imports: &'a BTreeMap<String, ImportTarget>,
    lookup: &'a DynamicFunctionIndex,
    ordinal: usize,
}

impl DynamicAnalyzer<'_> {
    fn process_children(&mut self, node: Node<'_>) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.process_statement(child);
        }
    }

    fn process_statement(&mut self, node: Node<'_>) {
        match node.kind() {
            "function_declaration"
            | "generator_function_declaration"
            | "function_definition"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class_definition" => (),
            "statement_block" => {
                self.scopes.push(BTreeMap::new());
                self.process_children(node);
                self.scopes.pop();
            }
            "lexical_declaration" => self.process_declarators(node, BindingKind::Lexical),
            "variable_declaration" => self.process_declarators(node, BindingKind::FunctionVar),
            "assignment" | "assignment_expression" => {
                self.process_binding(
                    node.child_by_field_name("left"),
                    node.child_by_field_name("right"),
                    node.start_position().row + 1,
                    BindingKind::Assign,
                );
            }
            "augmented_assignment" | "augmented_assignment_expression" => {
                self.process_augmented_assignment(node);
            }
            "if_statement" => self.process_if(node),
            "for_statement" | "for_in_statement" | "while_statement" | "do_statement" => {
                self.process_loop(node);
            }
            "switch_statement" | "match_statement" => self.process_switch_or_match(node),
            "try_statement" => self.process_try(node),
            "return_statement" => {
                let value = node
                    .child_by_field_name("argument")
                    .or_else(|| node.named_child(0));
                let sources = value.map(|value| self.eval_expr(value)).unwrap_or_default();
                self.connect_return(&sources, node.start_position().row + 1);
            }
            "expression_statement" => {
                if let Some(expression) = node.named_child(0) {
                    if matches!(
                        expression.kind(),
                        "assignment"
                            | "assignment_expression"
                            | "augmented_assignment"
                            | "augmented_assignment_expression"
                    ) {
                        self.process_statement(expression);
                    } else {
                        self.eval_expr(expression);
                    }
                }
            }
            _ => self.process_children(node),
        }
    }

    fn process_declarators(&mut self, node: Node<'_>, kind: BindingKind) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "variable_declarator" {
                self.process_binding(
                    child.child_by_field_name("name"),
                    child.child_by_field_name("value"),
                    child.start_position().row + 1,
                    kind,
                );
            }
        }
    }

    fn process_augmented_assignment(&mut self, node: Node<'_>) {
        let Some(left) = node.child_by_field_name("left") else {
            return;
        };
        let line = node.start_position().row + 1;
        if matches!(left.kind(), "member_expression" | "attribute") {
            self.process_binding(
                Some(left),
                node.child_by_field_name("right"),
                line,
                BindingKind::Assign,
            );
            return;
        }
        let Some(name) = binding_name(left, self.file) else {
            self.unresolved(format!(
                "unsupported {} destructuring assignment",
                language(self.file)
            ));
            return;
        };
        let mut sources = self.resolve_binding(&name);
        if let Some(right) = node.child_by_field_name("right") {
            sources.extend(self.eval_expr(right));
        }
        sources.sort_unstable();
        sources.dedup();
        let target = self.add_node(FlowNodeKind::Local, line, &name, "local");
        self.connect(
            &sources,
            target,
            FlowEdgeKind::Transformation,
            line,
            format!("update {name}"),
        );
        self.insert_binding(name, target, BindingKind::Assign);
    }

    fn process_binding(
        &mut self,
        left: Option<Node<'_>>,
        right: Option<Node<'_>>,
        line: usize,
        kind: BindingKind,
    ) {
        let Some(left) = left else { return };
        if matches!(left.kind(), "member_expression" | "attribute") {
            let value_sources = right.map(|right| self.eval_expr(right)).unwrap_or_default();
            let fields = self.eval_field(left, FlowEdgeKind::FieldWrite);
            for field in fields {
                self.connect(
                    &value_sources,
                    field,
                    FlowEdgeKind::Mutation,
                    line,
                    "mutate field".into(),
                );
            }
            return;
        }
        let Some(name) = binding_name(left, self.file) else {
            self.unresolved(format!(
                "unsupported {} destructuring assignment",
                language(self.file)
            ));
            return;
        };
        let sources = right.map(|right| self.eval_expr(right)).unwrap_or_default();
        let target = self.add_node(FlowNodeKind::Local, line, &name, "local");
        self.connect(
            &sources,
            target,
            FlowEdgeKind::Assignment,
            line,
            format!("assign {name}"),
        );
        self.insert_binding(name, target, kind);
    }

    fn insert_binding(&mut self, name: String, target: NodeId, kind: BindingKind) {
        insert_scoped_binding(&mut self.scopes, name, target, kind);
    }

    fn resolve_binding(&self, name: &str) -> Vec<NodeId> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
            .unwrap_or_default()
    }

    fn connect_return(&mut self, sources: &[NodeId], line: usize) {
        let target = self.graph.functions[self.function_index].return_node;
        self.connect(
            sources,
            target,
            FlowEdgeKind::Assignment,
            line,
            "return".into(),
        );
    }

    fn add_node(&mut self, kind: FlowNodeKind, line: usize, name: &str, category: &str) -> NodeId {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        let function = &self.graph.functions[self.function_index];
        add_location(
            self.graph,
            FlowLocation {
                id: format!(
                    "flow:{}:{}:{}:{}-{ordinal}",
                    language(self.file),
                    stable_path(self.root, &self.file.file.path),
                    self.id_prefix,
                    category
                ),
                kind,
                language: language(self.file).into(),
                path: self.file.file.display_path.clone(),
                line,
                function: function.symbol.clone(),
                module: function.module.clone(),
                name: name.into(),
            },
        )
    }

    fn connect(
        &mut self,
        sources: &[NodeId],
        target: NodeId,
        kind: FlowEdgeKind,
        line: usize,
        name: String,
    ) {
        self.graph.connect_sources(
            sources,
            target,
            kind,
            (&self.file.file.display_path, line, &name),
        );
    }

    fn unresolved(&mut self, reason: impl Into<String>) {
        let symbol = self.graph.functions[self.function_index].symbol.clone();
        self.graph
            .unresolved_in_function(language(self.file), &symbol, reason);
    }
}

fn insert_scoped_binding(
    scopes: &mut [ScopeMap],
    name: String,
    target: NodeId,
    kind: BindingKind,
) {
    match kind {
        BindingKind::Lexical => {
            if let Some(scope) = scopes.last_mut() {
                scope.insert(name, vec![target]);
            }
        }
        BindingKind::FunctionVar => {
            if let Some(scope) = scopes.first_mut() {
                scope.insert(name, vec![target]);
            }
        }
        BindingKind::Assign => {
            if let Some(scope) = scopes.iter_mut().rev().find(|s| s.contains_key(&name)) {
                scope.insert(name, vec![target]);
            } else if let Some(scope) = scopes.first_mut() {
                scope.insert(name, vec![target]);
            }
        }
    }
}
