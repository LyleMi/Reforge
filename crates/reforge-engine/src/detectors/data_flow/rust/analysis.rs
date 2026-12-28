use std::collections::BTreeMap;

use tree_sitter::Node;

use crate::model::FlowEdgeKind;

use super::super::NODE_IDENTIFIER;
use super::super::model::{FlowGraph, NodeId};
use super::types::{extract_simple_type_name, pattern_bindings, unwrap_pattern_type};
use super::{AnalyzerInit, FunctionAnalyzer, dedup, text};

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
            local_closures: vec![BTreeMap::new()],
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
        if let Some(param_types) = self
            .rust_index
            .function_param_types
            .get(&self.function_index)
        {
            for (name, ty) in param_types {
                self.binding_types[0].insert(name.clone(), ty.clone());
            }
        }
    }

    pub(super) fn process_block(&mut self, block: Node<'_>, function_body: bool) -> Vec<NodeId> {
        if !function_body {
            self.scopes.push(BTreeMap::new());
            self.binding_types.push(BTreeMap::new());
            self.local_closures.push(BTreeMap::new());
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
            self.local_closures.pop();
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
        if pattern.kind() == NODE_IDENTIFIER
            && let Some(value_node) = value
            && value_node.kind() == "closure_expression"
            && let Some(name) = text(pattern, self.file)
        {
            if let Some(closure_scope) = self.local_closures.last_mut() {
                closure_scope.insert(name, (value_node.start_byte(), value_node.end_byte()));
            }
            return;
        }
        let self_type = self
            .enclosing_impl
            .as_ref()
            .map(|ctx| ctx.short_type.as_str());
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
        if let Some(alternative) = declaration.child_by_field_name("alternative") {
            self.process_statement_expression(alternative);
        }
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
        let effective_type = unwrap_pattern_type(pattern, self.file, inferred_type);
        let bindings = pattern_bindings(pattern, self.file);
        let single_binding = bindings.len() == 1;
        for (binding, line) in bindings {
            let node = self.new_local(&binding, line);
            self.connect_sources(sources, node, line, format!("assign to {binding}"));
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(binding.clone(), vec![node]);
            }
            if single_binding
                && let Some(ty) = &effective_type
                && let Some(type_scope) = self.binding_types.last_mut()
            {
                type_scope.insert(binding, ty.clone());
            }
        }
    }

    pub(super) fn process_assignment(&mut self, assignment: Node<'_>) {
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

    pub(super) fn process_return(&mut self, expression: Node<'_>) {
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
}
