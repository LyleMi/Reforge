use super::*;

impl DynamicAnalyzer<'_> {
    pub(super) fn process_if(&mut self, node: Node<'_>) {
        if let Some(condition) = node.child_by_field_name("condition") {
            self.eval_expr(condition);
        }
        let before = self.scopes.clone();
        let mut branches = Vec::new();
        if let Some(consequence) = node.child_by_field_name("consequence") {
            branches.push(self.run_branch(&before, consequence));
        }
        let has_else = self.collect_if_alternatives(node, &before, &mut branches);
        if !has_else {
            branches.push(before);
        }
        self.scopes = merge_scopes(branches);
    }

    fn collect_if_alternatives(
        &mut self,
        node: Node<'_>,
        before: &[ScopeMap],
        branches: &mut Vec<Vec<ScopeMap>>,
    ) -> bool {
        let mut has_else = false;
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "elif_clause" => {
                    self.scopes = before.to_vec();
                    if let Some(condition) = child.child_by_field_name("condition") {
                        self.eval_expr(condition);
                    }
                    if let Some(consequence) = child.child_by_field_name("consequence") {
                        self.process_statement(consequence);
                    }
                    branches.push(self.scopes.clone());
                }
                "else_clause" => {
                    has_else = true;
                    self.scopes = before.to_vec();
                    if let Some(body) = child.child_by_field_name("body") {
                        self.process_statement(body);
                    } else {
                        self.process_children(child);
                    }
                    branches.push(self.scopes.clone());
                }
                _ => {}
            }
        }
        has_else
    }

    fn run_branch(&mut self, before: &[ScopeMap], statement: Node<'_>) -> Vec<ScopeMap> {
        self.scopes = before.to_vec();
        self.process_statement(statement);
        self.scopes.clone()
    }

    pub(super) fn process_loop(&mut self, node: Node<'_>) {
        let scoped = self.file.family == LanguageFamily::JavaScriptTypeScript
            && matches!(node.kind(), "for_statement" | "for_in_statement");
        if scoped {
            self.scopes.push(BTreeMap::new());
        }
        self.process_loop_header(node, scoped);
        let before = self.scopes.clone();
        let mut branches = vec![before.clone()];
        if let Some(body) = node.child_by_field_name("body") {
            self.scopes = before;
            self.process_statement(body);
            if let Some(increment) = node.child_by_field_name("increment") {
                self.eval_expr(increment);
            }
            branches.push(self.scopes.clone());
        }
        self.scopes = merge_scopes(branches);
        if scoped {
            self.scopes.pop();
        }
    }

    fn process_loop_header(&mut self, node: Node<'_>, scoped: bool) {
        if let Some(initializer) = node.child_by_field_name("initializer") {
            self.process_statement(initializer);
        }
        if let Some(condition) = node.child_by_field_name("condition") {
            self.eval_expr(condition);
        }
        if matches!(node.kind(), "for_statement" | "for_in_statement") {
            self.bind_loop_variable(node, scoped);
        }
    }

    fn bind_loop_variable(&mut self, node: Node<'_>, scoped: bool) {
        let Some(right) = node.child_by_field_name("right") else {
            return;
        };
        let iter_sources = self.eval_expr(right);
        let Some(left) = node.child_by_field_name("left") else {
            return;
        };
        let Some(name) = binding_name(left, self.file) else {
            return;
        };
        let line = left.start_position().row + 1;
        let target = self.add_node(FlowNodeKind::Local, line, &name, "local");
        self.connect(
            &iter_sources,
            target,
            FlowEdgeKind::Assignment,
            line,
            format!("loop {name}"),
        );
        let kind = if scoped {
            BindingKind::Lexical
        } else {
            BindingKind::Assign
        };
        self.insert_binding(name, target, kind);
    }

    pub(super) fn process_switch_or_match(&mut self, node: Node<'_>) {
        if let Some(value) = node
            .child_by_field_name("value")
            .or_else(|| node.child_by_field_name("subject"))
        {
            self.eval_expr(value);
        }
        let before = self.scopes.clone();
        let mut branches = Vec::new();
        let mut has_default = false;
        if let Some(body) = node.child_by_field_name("body") {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                match child.kind() {
                    "switch_case" | "case_clause" => {
                        self.scopes = before.clone();
                        self.process_children(child);
                        branches.push(self.scopes.clone());
                    }
                    "switch_default" => {
                        has_default = true;
                        self.scopes = before.clone();
                        self.process_children(child);
                        branches.push(self.scopes.clone());
                    }
                    _ => {}
                }
            }
        }
        if !has_default {
            branches.push(before);
        }
        self.scopes = merge_scopes(branches);
    }

    pub(super) fn process_try(&mut self, node: Node<'_>) {
        let before = self.scopes.clone();
        let mut branches = Vec::new();
        let mut after_try = before.clone();
        if let Some(body) = node.child_by_field_name("body") {
            after_try = self.run_branch(&before, body);
            branches.push(after_try.clone());
        }
        let handler_entry = merge_scopes(vec![before, after_try]);
        let mut finalizer = None;
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "catch_clause" | "except_clause" | "else_clause" => {
                    self.scopes = handler_entry.clone();
                    self.process_children(child);
                    branches.push(self.scopes.clone());
                }
                "finally_clause" => finalizer = Some(child),
                _ => {}
            }
        }
        if !branches.is_empty() {
            self.scopes = merge_scopes(branches);
        }
        if let Some(finalizer) = finalizer {
            self.process_children(finalizer);
        }
    }
}

pub(super) fn merge_scopes(branches: Vec<Vec<ScopeMap>>) -> Vec<ScopeMap> {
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
