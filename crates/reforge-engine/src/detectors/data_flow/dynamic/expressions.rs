use super::*;

impl DynamicAnalyzer<'_> {
    pub(super) fn eval_expr(&mut self, node: Node<'_>) -> Vec<NodeId> {
        match node.kind() {
            NODE_IDENTIFIER => node_text(node, self.file)
                .map(|name| self.resolve_binding(&name))
                .unwrap_or_default(),
            "this" => self.resolve_binding("this"),
            "call_expression" | "call" => self.eval_call(node),
            "parenthesized_expression"
            | "await_expression"
            | "await"
            | "as_expression"
            | "satisfies_expression"
            | "non_null_expression" => node
                .named_child(0)
                .map(|child| self.eval_expr(child))
                .unwrap_or_default(),
            "type_assertion" => node
                .child_by_field_name("body")
                .or_else(|| node.named_child(1))
                .or_else(|| node.named_child(0))
                .map(|child| self.eval_expr(child))
                .unwrap_or_default(),
            "ternary_expression" => self.eval_ternary(node),
            "conditional_expression" => self.eval_python_conditional(node),
            "member_expression" | "attribute" => self.eval_field(node, FlowEdgeKind::FieldRead),
            kind if is_literal(kind) => {
                let node_id = self.add_node(
                    FlowNodeKind::Literal,
                    node.start_position().row + 1,
                    "literal",
                    "literal",
                );
                vec![node_id]
            }
            _ => self.eval_transformation(node),
        }
    }

    fn eval_ternary(&mut self, node: Node<'_>) -> Vec<NodeId> {
        if let Some(condition) = node.child_by_field_name("condition") {
            self.eval_expr(condition);
        }
        let mut values = Vec::new();
        if let Some(consequence) = node.child_by_field_name("consequence") {
            values.extend(self.eval_expr(consequence));
        }
        if let Some(alternative) = node.child_by_field_name("alternative") {
            values.extend(self.eval_expr(alternative));
        }
        values.sort_unstable();
        values.dedup();
        values
    }

    fn eval_python_conditional(&mut self, node: Node<'_>) -> Vec<NodeId> {
        let mut cursor = node.walk();
        let children = node.named_children(&mut cursor).collect::<Vec<_>>();
        if children.len() == 3 {
            self.eval_expr(children[1]);
            let mut values = self.eval_expr(children[0]);
            values.extend(self.eval_expr(children[2]));
            values.sort_unstable();
            values.dedup();
            return values;
        }
        self.eval_transformation(node)
    }

    fn eval_transformation(&mut self, node: Node<'_>) -> Vec<NodeId> {
        let sources = self.eval_named_children(node);
        if sources.is_empty() {
            return sources;
        }
        let transformation = self.add_node(
            FlowNodeKind::Local,
            node.start_position().row + 1,
            "transformation",
            "transform",
        );
        self.connect(
            &sources,
            transformation,
            FlowEdgeKind::Transformation,
            node.start_position().row + 1,
            format!("{} transformation", language(self.file)),
        );
        vec![transformation]
    }

    pub(super) fn eval_named_children(&mut self, node: Node<'_>) -> Vec<NodeId> {
        let mut values = Vec::new();
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            values.extend(self.eval_expr(child));
        }
        values.sort_unstable();
        values.dedup();
        values
    }

    pub(super) fn eval_field(&mut self, node: Node<'_>, edge_kind: FlowEdgeKind) -> Vec<NodeId> {
        let object = node
            .child_by_field_name("object")
            .or_else(|| node.child_by_field_name("value"))
            .map(|object| self.eval_expr(object))
            .unwrap_or_default();
        let name = node
            .child_by_field_name("property")
            .or_else(|| node.child_by_field_name("attribute"))
            .and_then(|property| node_text(property, self.file))
            .unwrap_or_else(|| "field".into());
        let field = self.add_node(
            FlowNodeKind::Field,
            node.start_position().row + 1,
            &name,
            "field",
        );
        self.connect(
            &object,
            field,
            edge_kind,
            node.start_position().row + 1,
            format!(
                "{} field {name}",
                if edge_kind == FlowEdgeKind::FieldRead {
                    "read"
                } else {
                    "write"
                }
            ),
        );
        vec![field]
    }
}
