use std::collections::BTreeMap;

use tree_sitter::Node;

use crate::detectors::similarity::ParsedSourceFile;
use crate::model::{FlowEdgeKind, FlowLocation, FlowNodeKind};

use super::super::NODE_IDENTIFIER;
use super::super::model::{FlowGraph, NodeId};
use super::types::{ImplContext, RustIndex, extract_simple_type_name, pattern_bindings};
use super::{ScopeMap, TypeScopeMap, contains_binding_use, dedup, is_literal, text};

pub(super) struct AnalyzerInit<'a> {
    pub file: &'a ParsedSourceFile,
    pub rust_index: &'a RustIndex,
    pub function_index: usize,
    pub enclosing_impl: Option<ImplContext>,
    pub stable_path: String,
}

pub(super) struct FunctionAnalyzer<'a> {
    pub(super) file: &'a ParsedSourceFile,
    pub(super) graph: &'a mut FlowGraph,
    pub(super) rust_index: &'a RustIndex,
    pub(super) function_index: usize,
    pub(super) enclosing_impl: Option<ImplContext>,
    pub(super) scopes: Vec<ScopeMap>,
    pub(super) binding_types: Vec<TypeScopeMap>,
    pub(super) ordinal: usize,
    pub(super) stable_path: String,
}

impl<'a> FunctionAnalyzer<'a> {
    pub(super) fn new(init: AnalyzerInit<'a>, graph: &'a mut FlowGraph) -> Self {
        Self {
            file: init.file,
            graph,
            rust_index: init.rust_index,
            function_index: init.function_index,
            enclosing_impl: init.enclosing_impl,
            scopes: vec![BTreeMap::new()],
            binding_types: vec![BTreeMap::new()],
            ordinal: 0,
            stable_path: init.stable_path,
        }
    }

    pub(super) fn seed_parameters(&mut self) {
        let parameters = self.graph.functions[self.function_index]
            .parameter_nodes
            .clone();
        for parameter in parameters {
            let name = self.graph.nodes[parameter].name.clone();
            self.scopes[0].insert(name, vec![parameter]);
        }
        if let Some(param_types) = self.rust_index.function_param_types.get(&self.function_index) {
            for (name, ty) in param_types {
                self.binding_types[0].insert(name.clone(), ty.clone());
            }
        }
    }

    pub(super) fn process_block(&mut self, block: Node<'_>, function_body: bool) -> Vec<NodeId> {
        if !function_body {
            self.scopes.push(BTreeMap::new());
            self.binding_types.push(BTreeMap::new());
        }
        let mut tail = Vec::new();
        let mut cursor = block.walk();
        let children = block.named_children(&mut cursor).collect::<Vec<_>>();
        for (index, child) in children.iter().copied().enumerate() {
            let is_tail = index + 1 == children.len()
                && !matches!(child.kind(), "let_declaration" | "expression_statement");
            match child.kind() {
                "let_declaration" => self.process_let(child),
                "expression_statement" => {
                    if let Some(expression) = child.named_child(0) {
                        self.process_statement_expression(expression);
                    }
                }
                "return_expression" => self.process_return(child),
                "function_item" => {}
                _ if is_tail => tail = self.eval_expr(child),
                _ => self.process_statement_expression(child),
            }
        }
        if !function_body {
            self.scopes.pop();
            self.binding_types.pop();
        }
        tail
    }

    pub(super) fn process_statement_expression(&mut self, expression: Node<'_>) {
        match expression.kind() {
            "return_expression" => self.process_return(expression),
            "assignment_expression" | "compound_assignment_expr" => {
                self.process_assignment(expression)
            }
            "if_expression" | "match_expression" | "loop_expression" | "while_expression"
            | "for_expression" => self.process_control(expression),
            "block" => {
                self.process_block(expression, false);
            }
            _ => {
                self.eval_expr(expression);
            }
        }
    }

    fn process_let(&mut self, declaration: Node<'_>) {
        let Some(pattern) = declaration.child_by_field_name("pattern") else {
            return;
        };
        let value = declaration.child_by_field_name("value");
        let self_type = self.enclosing_impl.as_ref().map(|ctx| ctx.short_type.as_str());
        let annotated_type = declaration
            .child_by_field_name("type")
            .and_then(|ty| extract_simple_type_name(ty, self.file, self_type));
        if pattern.kind() == "tuple_pattern"
            && let Some(value) = value
            && value.kind() == "tuple_expression"
            && self.process_tuple_let(pattern, value)
        {
            return;
        }
        let sources = value.map(|value| self.eval_expr(value)).unwrap_or_default();
        let inferred_type =
            annotated_type.or_else(|| value.and_then(|value| self.infer_expr_type(value)));
        self.bind_pattern(pattern, &sources, inferred_type.as_deref());
    }

    fn process_tuple_let(&mut self, pattern: Node<'_>, value: Node<'_>) -> bool {
        let mut pattern_cursor = pattern.walk();
        let patterns = pattern
            .named_children(&mut pattern_cursor)
            .collect::<Vec<_>>();
        let mut value_cursor = value.walk();
        let values = value.named_children(&mut value_cursor).collect::<Vec<_>>();
        if patterns.len() != values.len() {
            return false;
        }
        for (pattern, value) in patterns.into_iter().zip(values) {
            let sources = self.eval_expr(value);
            let inferred = self.infer_expr_type(value);
            self.bind_pattern(pattern, &sources, inferred.as_deref());
        }
        true
    }

    pub(super) fn bind_pattern(
        &mut self,
        pattern: Node<'_>,
        sources: &[NodeId],
        inferred_type: Option<&str>,
    ) {
        let bindings = pattern_bindings(pattern, self.file);
        let single_binding = bindings.len() == 1;
        for (binding, line) in bindings {
            let node = self.new_local(&binding, line);
            self.connect_sources(sources, node, line, format!("assign to {binding}"));
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(binding.clone(), vec![node]);
            }
            if single_binding
                && let Some(ty) = inferred_type
                && let Some(type_scope) = self.binding_types.last_mut()
            {
                type_scope.insert(binding, ty.to_owned());
            }
        }
    }

    fn process_assignment(&mut self, assignment: Node<'_>) {
        let Some(left) = assignment.child_by_field_name("left") else {
            return;
        };
        let Some(right) = assignment.child_by_field_name("right") else {
            return;
        };
        let mut sources = self.eval_expr(right);
        let is_compound = assignment.kind() == "compound_assignment_expr";
        if left.kind() == "field_expression" {
            self.assign_field(left, &sources);
            return;
        }
        if left.kind() != NODE_IDENTIFIER {
            self.unresolved("unsupported Rust assignment target");
            return;
        }
        let Some(name) = text(left, self.file) else {
            return;
        };
        let Some(existing) = self.resolve_binding(&name) else {
            self.unresolved("assignment to unresolved Rust binding");
            return;
        };
        if is_compound {
            sources.extend(existing);
            sources = dedup(sources);
        }
        let line = left.start_position().row + 1;
        let node = self.new_local(&name, line);
        let edge_kind = if is_compound {
            FlowEdgeKind::Transformation
        } else {
            FlowEdgeKind::Assignment
        };
        self.connect_sources_kind(&sources, node, edge_kind, line, format!("reassign {name}"));
        self.replace_binding(&name, node);
        if !is_compound && let Some(ty) = self.infer_expr_type(right) {
            self.replace_binding_type(&name, ty);
        }
    }

    fn assign_field(&mut self, left: Node<'_>, sources: &[NodeId]) {
        let targets = self.eval_field(left, FlowEdgeKind::FieldWrite);
        for target in targets {
            self.connect_sources_kind(
                sources,
                target,
                FlowEdgeKind::Mutation,
                left.start_position().row + 1,
                "mutate field".into(),
            );
        }
    }

    fn process_return(&mut self, expression: Node<'_>) {
        let sources = expression
            .named_child(0)
            .map(|value| self.eval_expr(value))
            .unwrap_or_default();
        self.connect_return(sources, expression.start_position().row + 1);
    }

    pub(super) fn connect_return(&mut self, sources: Vec<NodeId>, line: usize) {
        let target = self.graph.functions[self.function_index].return_node;
        self.connect_sources(&sources, target, line, "return value".into());
    }

    pub(super) fn eval_expr(&mut self, expression: Node<'_>) -> Vec<NodeId> {
        match expression.kind() {
            NODE_IDENTIFIER | "self" => text(expression, self.file)
                .and_then(|name| self.resolve_binding(&name))
                .unwrap_or_default(),
            "call_expression" => self.eval_call(expression),
            "reference_expression" => expression
                .child_by_field_name("value")
                .or_else(|| expression.named_child(0))
                .map(|child| self.eval_expr(child))
                .unwrap_or_default(),
            "parenthesized_expression" | "try_expression" => expression
                .named_child(0)
                .map(|child| self.eval_expr(child))
                .unwrap_or_default(),
            "tuple_expression" | "array_expression" => {
                self.eval_collection_construction(expression)
            }
            "struct_expression" => self.eval_struct_construction(expression),
            "binary_expression" => self.eval_binary_transformation(expression),
            "unary_expression" => self.eval_unary_expression(expression),
            "type_cast_expression" => self.eval_cast_transformation(expression),
            "return_expression" => {
                self.process_return(expression);
                Vec::new()
            }
            "assignment_expression" | "compound_assignment_expr" => {
                self.process_assignment(expression);
                Vec::new()
            }
            "if_expression" | "match_expression" | "loop_expression" | "while_expression"
            | "for_expression" => {
                if contains_binding_use(expression, self.file, &self.scopes) {
                    self.unresolved("unsupported Rust control-flow value merge");
                }
                self.process_control(expression);
                Vec::new()
            }
            "block" => self.process_block(expression, false),
            "closure_expression" => {
                self.unresolved("unsupported Rust closure flow");
                Vec::new()
            }
            "await_expression" => {
                self.unresolved("unsupported Rust async flow");
                Vec::new()
            }
            "field_expression" => self.eval_field(expression, FlowEdgeKind::FieldRead),
            "macro_invocation" => {
                self.unresolved("unsupported Rust macro flow");
                Vec::new()
            }
            kind if is_literal(kind) => Vec::new(),
            _ => {
                if contains_binding_use(expression, self.file, &self.scopes) {
                    self.unresolved(format!(
                        "unsupported Rust {} value transform",
                        expression.kind()
                    ));
                }
                Vec::new()
            }
        }
    }

    fn eval_collection_construction(&mut self, expression: Node<'_>) -> Vec<NodeId> {
        let mut sources = Vec::new();
        let mut cursor = expression.walk();
        for child in expression.named_children(&mut cursor) {
            sources.extend(self.eval_expr(child));
        }
        let sources = dedup(sources);
        if sources.is_empty() {
            return Vec::new();
        }
        let label = if expression.kind() == "tuple_expression" {
            "tuple"
        } else {
            "array"
        };
        self.emit_construction(&sources, expression.start_position().row + 1, label)
    }

    fn eval_struct_construction(&mut self, expression: Node<'_>) -> Vec<NodeId> {
        let mut sources = Vec::new();
        if let Some(body) = expression.child_by_field_name("body") {
            let mut cursor = body.walk();
            for field in body.named_children(&mut cursor) {
                self.collect_struct_field_sources(field, &mut sources);
            }
        }
        let sources = dedup(sources);
        if sources.is_empty() {
            return Vec::new();
        }
        let struct_name = expression
            .child_by_field_name("name")
            .and_then(|name| text(name, self.file))
            .unwrap_or_else(|| "struct".into());
        self.emit_construction(&sources, expression.start_position().row + 1, &struct_name)
    }

    fn collect_struct_field_sources(&mut self, field: Node<'_>, sources: &mut Vec<NodeId>) {
        match field.kind() {
            "field_initializer" => {
                if let Some(value) = field.child_by_field_name("value") {
                    sources.extend(self.eval_expr(value));
                }
            }
            "shorthand_field_initializer" => {
                if let Some(name) = text(field, self.file)
                    && let Some(bound) = self.resolve_binding(&name)
                {
                    sources.extend(bound);
                }
            }
            "base_field_initializer" => {
                if let Some(base) = field.named_child(0) {
                    sources.extend(self.eval_expr(base));
                }
            }
            _ => {}
        }
    }

    fn eval_binary_transformation(&mut self, expression: Node<'_>) -> Vec<NodeId> {
        let mut sources = Vec::new();
        if let Some(left) = expression.child_by_field_name("left") {
            sources.extend(self.eval_expr(left));
        }
        if let Some(right) = expression.child_by_field_name("right") {
            sources.extend(self.eval_expr(right));
        }
        let sources = dedup(sources);
        if sources.is_empty() {
            return Vec::new();
        }
        self.emit_transformation(
            &sources,
            expression.start_position().row + 1,
            "binary transform",
        )
    }

    fn eval_unary_expression(&mut self, expression: Node<'_>) -> Vec<NodeId> {
        let sources = expression
            .child_by_field_name("value")
            .or_else(|| expression.named_child(0))
            .map(|child| self.eval_expr(child))
            .unwrap_or_default();
        if sources.is_empty() {
            return Vec::new();
        }
        if text(expression, self.file).is_some_and(|raw| raw.trim_start().starts_with('*')) {
            return sources;
        }
        self.emit_transformation(
            &sources,
            expression.start_position().row + 1,
            "unary transform",
        )
    }

    fn eval_cast_transformation(&mut self, expression: Node<'_>) -> Vec<NodeId> {
        let sources = expression
            .child_by_field_name("value")
            .or_else(|| expression.named_child(0))
            .map(|child| self.eval_expr(child))
            .unwrap_or_default();
        if sources.is_empty() {
            return Vec::new();
        }
        self.emit_transformation(
            &sources,
            expression.start_position().row + 1,
            "cast transform",
        )
    }

    pub(super) fn emit_transformation(
        &mut self,
        sources: &[NodeId],
        line: usize,
        label: &str,
    ) -> Vec<NodeId> {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        let node = self.add_node(
            FlowNodeKind::Local,
            line,
            label,
            &format!("transform-{ordinal}"),
        );
        self.connect_sources_kind(
            sources,
            node,
            FlowEdgeKind::Transformation,
            line,
            label.to_owned(),
        );
        vec![node]
    }

    pub(super) fn emit_construction(
        &mut self,
        sources: &[NodeId],
        line: usize,
        label: &str,
    ) -> Vec<NodeId> {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        let node = self.add_node(
            FlowNodeKind::Local,
            line,
            label,
            &format!("construct-{ordinal}"),
        );
        self.connect_sources_kind(
            sources,
            node,
            FlowEdgeKind::Construction,
            line,
            format!("construct {label}"),
        );
        vec![node]
    }

    fn eval_field(&mut self, field: Node<'_>, edge_kind: FlowEdgeKind) -> Vec<NodeId> {
        let Some(value) = field.child_by_field_name("value") else {
            return Vec::new();
        };
        let sources = self.eval_expr(value);
        if sources.is_empty() {
            self.unresolved("unresolved Rust field base");
            return Vec::new();
        }
        let name = field
            .child_by_field_name("field")
            .and_then(|node| text(node, self.file))
            .unwrap_or_else(|| "field".into());
        let line = field.start_position().row + 1;
        let ordinal = self.ordinal;
        self.ordinal += 1;
        let node = self.add_node(
            FlowNodeKind::Field,
            line,
            &name,
            &format!("field-{ordinal}-{name}"),
        );
        let action = if edge_kind == FlowEdgeKind::FieldRead {
            "read"
        } else {
            "write"
        };
        self.connect_sources_kind(&sources, node, edge_kind, line, format!("{action} field {name}"));
        vec![node]
    }

    fn new_local(&mut self, name: &str, line: usize) -> NodeId {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        self.add_node(FlowNodeKind::Local, line, name, &format!("local-{ordinal}"))
    }

    pub(super) fn add_node(
        &mut self,
        kind: FlowNodeKind,
        line: usize,
        name: &str,
        suffix: &str,
    ) -> NodeId {
        let function = &self.graph.functions[self.function_index];
        let id = self.graph.nodes.len();
        self.graph.nodes.push(FlowLocation {
            id: format!("flow:{}:{}:{}", self.stable_path, function.symbol, suffix),
            kind,
            language: "rust".into(),
            path: self.file.file.display_path.clone(),
            line,
            function: function.symbol.clone(),
            module: function.module.clone(),
            name: name.to_string(),
        });
        id
    }

    pub(super) fn connect_sources(
        &mut self,
        sources: &[NodeId],
        target: NodeId,
        line: usize,
        name: String,
    ) {
        self.connect_sources_kind(sources, target, FlowEdgeKind::Assignment, line, name);
    }

    pub(super) fn connect_sources_kind(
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

    pub(super) fn unresolved(&mut self, reason: impl Into<String>) {
        let symbol = self.graph.functions[self.function_index].symbol.clone();
        self.graph.unresolved_in_function("rust", &symbol, reason);
    }

    fn resolve_binding(&self, name: &str) -> Option<Vec<NodeId>> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    fn replace_binding(&mut self, name: &str, node: NodeId) {
        if let Some(scope) = self
            .scopes
            .iter_mut()
            .rev()
            .find(|scope| scope.contains_key(name))
        {
            scope.insert(name.to_string(), vec![node]);
        }
    }

    pub(super) fn resolve_binding_type(&self, name: &str) -> Option<String> {
        self.binding_types
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    fn replace_binding_type(&mut self, name: &str, ty: String) {
        if let Some(scope) = self
            .binding_types
            .iter_mut()
            .rev()
            .find(|scope| scope.contains_key(name))
        {
            scope.insert(name.to_string(), ty);
        } else if let Some(scope) = self.binding_types.last_mut() {
            scope.insert(name.to_string(), ty);
        }
    }
}
