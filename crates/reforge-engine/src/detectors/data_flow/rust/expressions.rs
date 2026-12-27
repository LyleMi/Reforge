use tree_sitter::Node;

use crate::model::{FlowEdgeKind, FlowNodeKind};

use super::super::NODE_IDENTIFIER;
use super::super::model::NodeId;
use super::{FunctionAnalyzer, contains_binding_use, dedup, is_literal, text};

impl FunctionAnalyzer<'_> {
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
            "parenthesized_expression" | "try_expression" | "await_expression" => expression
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
            "if_expression" => self.process_if(expression),
            "match_expression" => self.process_match(expression),
            "loop_expression" | "while_expression" | "for_expression" => {
                if contains_binding_use(expression, self.file, &self.scopes) {
                    self.unresolved("unsupported Rust control-flow value merge");
                }
                self.process_control(expression);
                Vec::new()
            }
            "block" => self.process_block(expression, false),
            "closure_expression" => self.eval_standalone_closure(expression),
            "field_expression" => self.eval_field(expression, FlowEdgeKind::FieldRead),
            "macro_invocation" => self.eval_macro(expression),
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

    fn eval_standalone_closure(&mut self, closure: Node<'_>) -> Vec<NodeId> {
        let param_count = closure
            .child_by_field_name("parameters")
            .map(|params| {
                let mut cursor = params.walk();
                params.named_children(&mut cursor).count()
            })
            .unwrap_or(0);
        if param_count == 0 {
            return super::closures::eval_closure_with_args(self, closure, &[], &[]);
        }
        // Still evaluate the body so captured outer bindings flow into any inner calls,
        // while honestly noting that unbound closure parameters are unsupported.
        super::closures::eval_closure_with_args(self, closure, &[], &[]);
        self.unresolved("unsupported Rust closure flow");
        Vec::new()
    }

    fn eval_macro(&mut self, expression: Node<'_>) -> Vec<NodeId> {
        let macro_name = expression
            .child_by_field_name("macro")
            .and_then(|node| text(node, self.file))
            .unwrap_or_default();
        if !is_non_flowing_macro(&macro_name) {
            self.unresolved("unsupported Rust macro flow");
        }
        Vec::new()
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

    pub(super) fn eval_field(&mut self, field: Node<'_>, edge_kind: FlowEdgeKind) -> Vec<NodeId> {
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
        self.connect_sources_kind(
            &sources,
            node,
            edge_kind,
            line,
            format!("{action} field {name}"),
        );
        vec![node]
    }
}

fn is_non_flowing_macro(macro_name: &str) -> bool {
    let short_name = macro_name.rsplit("::").next().unwrap_or(macro_name);
    matches!(
        short_name,
        "unreachable"
            | "todo"
            | "unimplemented"
            | "cfg"
            | "file"
            | "line"
            | "column"
            | "module_path"
            | "include_str"
            | "include_bytes"
            | "env"
            | "option_env"
            | "concat"
            | "stringify"
    )
}
