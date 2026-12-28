use std::collections::BTreeMap;

use tree_sitter::Node;

use super::super::model::NodeId;
use super::{FunctionAnalyzer, ScopeMap, TypeScopeMap, dedup};

struct LetBinding<'tree> {
    pattern: Node<'tree>,
    sources: Vec<NodeId>,
    value_type: Option<String>,
}

impl FunctionAnalyzer<'_> {
    pub(super) fn process_control(&mut self, expression: Node<'_>) {
        match expression.kind() {
            "if_expression" => {
                self.process_if(expression);
            }
            "match_expression" => {
                self.process_match(expression);
            }
            "while_expression" => self.process_while(expression),
            "for_expression" => self.process_for(expression),
            "loop_expression" => self.process_loop(expression),
            _ => {}
        }
    }

    fn eval_condition<'tree>(&mut self, expression: Node<'tree>) -> Vec<LetBinding<'tree>> {
        let Some(condition) = expression.child_by_field_name("condition") else {
            return Vec::new();
        };
        let mut bindings = Vec::new();
        self.eval_condition_node(condition, &mut bindings);
        bindings
    }

    fn eval_condition_node<'tree>(
        &mut self,
        node: Node<'tree>,
        bindings: &mut Vec<LetBinding<'tree>>,
    ) {
        match node.kind() {
            "let_condition" => {
                let value_node = node.child_by_field_name("value");
                let sources = value_node
                    .map(|value| self.eval_expr(value))
                    .unwrap_or_default();
                let value_type = value_node.and_then(|value| self.infer_expr_type(value));
                if let Some(pattern) = node.child_by_field_name("pattern") {
                    bindings.push(LetBinding {
                        pattern,
                        sources,
                        value_type,
                    });
                }
            }
            "let_chain" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.eval_condition_node(child, bindings);
                }
            }
            _ => {
                self.eval_expr(node);
            }
        }
    }

    fn run_block_with_let(
        &mut self,
        block: Node<'_>,
        bindings: Vec<LetBinding<'_>>,
    ) -> Vec<NodeId> {
        if bindings.is_empty() {
            return self.process_block(block, false);
        }
        self.scopes.push(BTreeMap::new());
        self.binding_types.push(BTreeMap::new());
        self.local_closures.push(BTreeMap::new());
        for binding in bindings {
            self.bind_pattern(
                binding.pattern,
                &binding.sources,
                binding.value_type.as_deref(),
            );
        }
        let tail = self.process_block(block, true);
        self.scopes.pop();
        self.binding_types.pop();
        self.local_closures.pop();
        tail
    }

    pub(super) fn process_if(&mut self, expression: Node<'_>) -> Vec<NodeId> {
        let let_binding = self.eval_condition(expression);
        let before_scopes = self.scopes.clone();
        let before_types = self.binding_types.clone();
        let before_closures = self.local_closures.clone();
        let mut scope_branches = Vec::new();
        let mut type_branches = Vec::new();
        let mut value_sources = Vec::new();
        let mut has_else = false;

        if let Some(consequence) = expression.child_by_field_name("consequence") {
            self.scopes = before_scopes.clone();
            self.binding_types = before_types.clone();
            self.local_closures = before_closures.clone();
            value_sources.extend(self.run_block_with_let(consequence, let_binding));
            scope_branches.push(self.scopes.clone());
            type_branches.push(self.binding_types.clone());
        }

        if let Some(alternative) = expression.child_by_field_name("alternative") {
            has_else = true;
            self.scopes = before_scopes.clone();
            self.binding_types = before_types.clone();
            self.local_closures = before_closures.clone();
            value_sources.extend(self.eval_control_child(alternative));
            scope_branches.push(self.scopes.clone());
            type_branches.push(self.binding_types.clone());
        }

        if !has_else {
            scope_branches.push(before_scopes);
            type_branches.push(before_types);
        }

        self.scopes = merge_scopes(scope_branches);
        self.binding_types = merge_types(type_branches);
        self.local_closures = before_closures;
        dedup(value_sources)
    }

    pub(super) fn process_match(&mut self, expression: Node<'_>) -> Vec<NodeId> {
        let scrutinee_node = expression.child_by_field_name("value");
        let scrutinee_sources = scrutinee_node
            .map(|value| self.eval_expr(value))
            .unwrap_or_default();
        let scrutinee_type = scrutinee_node.and_then(|value| self.infer_expr_type(value));

        let before_scopes = self.scopes.clone();
        let before_types = self.binding_types.clone();
        let before_closures = self.local_closures.clone();
        let mut scope_branches = Vec::new();
        let mut type_branches = Vec::new();
        let mut value_sources = Vec::new();

        if let Some(body) = expression.child_by_field_name("body") {
            let mut cursor = body.walk();
            for arm in body.named_children(&mut cursor) {
                if arm.kind() != "match_arm" {
                    continue;
                }
                self.scopes = before_scopes.clone();
                self.binding_types = before_types.clone();
                self.local_closures = before_closures.clone();
                value_sources.extend(self.process_match_arm(
                    arm,
                    &scrutinee_sources,
                    scrutinee_type.as_deref(),
                ));
                scope_branches.push(self.scopes.clone());
                type_branches.push(self.binding_types.clone());
            }
        }

        if scope_branches.is_empty() {
            self.scopes = before_scopes;
            self.binding_types = before_types;
        } else {
            self.scopes = merge_scopes(scope_branches);
            self.binding_types = merge_types(type_branches);
        }
        self.local_closures = before_closures;
        dedup(value_sources)
    }

    fn process_match_arm(
        &mut self,
        arm: Node<'_>,
        scrutinee_sources: &[NodeId],
        scrutinee_type: Option<&str>,
    ) -> Vec<NodeId> {
        self.scopes.push(BTreeMap::new());
        self.binding_types.push(BTreeMap::new());
        self.local_closures.push(BTreeMap::new());
        if let Some(pattern) = arm.child_by_field_name("pattern") {
            self.bind_pattern(pattern, scrutinee_sources, scrutinee_type);
            if let Some(guard) = pattern.child_by_field_name("condition") {
                self.eval_expr(guard);
            }
        }
        let values = arm
            .child_by_field_name("value")
            .map(|value| self.eval_expr(value))
            .unwrap_or_default();
        self.scopes.pop();
        self.binding_types.pop();
        self.local_closures.pop();
        values
    }

    fn run_optional_loop_branch(&mut self, body: Option<Node<'_>>, bindings: Vec<LetBinding<'_>>) {
        let before_scopes = self.scopes.clone();
        let before_types = self.binding_types.clone();
        let before_closures = self.local_closures.clone();
        let mut scope_branches = vec![before_scopes.clone()];
        let mut type_branches = vec![before_types.clone()];
        if let Some(body) = body {
            self.scopes = before_scopes;
            self.binding_types = before_types;
            self.local_closures = before_closures.clone();
            self.run_block_with_let(body, bindings);
            scope_branches.push(self.scopes.clone());
            type_branches.push(self.binding_types.clone());
        }
        self.scopes = merge_scopes(scope_branches);
        self.binding_types = merge_types(type_branches);
        self.local_closures = before_closures;
    }

    fn process_while(&mut self, expression: Node<'_>) {
        let let_binding = self.eval_condition(expression);
        self.run_optional_loop_branch(expression.child_by_field_name("body"), let_binding);
    }

    fn process_for(&mut self, expression: Node<'_>) {
        let iter_sources = expression
            .child_by_field_name("value")
            .map(|value| self.eval_expr(value))
            .unwrap_or_default();
        let bindings = expression
            .child_by_field_name("pattern")
            .map(|pattern| LetBinding {
                pattern,
                sources: iter_sources,
                value_type: None,
            })
            .into_iter()
            .collect();
        self.run_optional_loop_branch(expression.child_by_field_name("body"), bindings);
    }

    fn process_loop(&mut self, expression: Node<'_>) {
        self.run_optional_loop_branch(expression.child_by_field_name("body"), Vec::new());
    }

    fn eval_control_child(&mut self, node: Node<'_>) -> Vec<NodeId> {
        if node.kind() == "block" {
            return self.process_block(node, false);
        }
        if node.kind() == "if_expression" {
            return self.process_if(node);
        }
        let mut values = Vec::new();
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            values.extend(self.eval_expr(child));
        }
        dedup(values)
    }
}

fn merge_scopes(branches: Vec<Vec<ScopeMap>>) -> Vec<ScopeMap> {
    let Some(depth) = branches.first().map(Vec::len) else {
        return vec![BTreeMap::new()];
    };
    let mut merged = vec![BTreeMap::<String, Vec<NodeId>>::new(); depth];
    for branch in branches {
        for (level, scope) in branch.into_iter().enumerate().take(depth) {
            for (name, nodes) in scope {
                merged[level].entry(name).or_default().extend(nodes);
            }
        }
    }
    for scope in &mut merged {
        for nodes in scope.values_mut() {
            nodes.sort_unstable();
            nodes.dedup();
        }
    }
    merged
}

fn merge_types(branches: Vec<Vec<TypeScopeMap>>) -> Vec<TypeScopeMap> {
    let Some(depth) = branches.first().map(Vec::len) else {
        return vec![BTreeMap::new()];
    };
    let mut merged = vec![BTreeMap::<String, String>::new(); depth];
    for branch in branches {
        for (level, scope) in branch.into_iter().enumerate().take(depth) {
            for (name, ty) in scope {
                merged[level].entry(name).or_insert(ty);
            }
        }
    }
    merged
}
