use tree_sitter::Node;

use super::super::NODE_IDENTIFIER;
use super::FunctionAnalyzer;
use super::calls::unwrap_generic_function;
use super::resolution::{resolve_function, resolve_method};
use super::text;

impl FunctionAnalyzer<'_> {
    pub(super) fn infer_expr_type(&self, expression: Node<'_>) -> Option<String> {
        match expression.kind() {
            "self" => self
                .enclosing_impl
                .as_ref()
                .map(|ctx| ctx.short_type.clone()),
            NODE_IDENTIFIER => text(expression, self.file)
                .and_then(|name| self.resolve_binding_type(&name)),
            "reference_expression" => expression
                .child_by_field_name("value")
                .or_else(|| expression.named_child(0))
                .and_then(|child| self.infer_expr_type(child)),
            "parenthesized_expression" | "try_expression" => expression
                .named_child(0)
                .and_then(|child| self.infer_expr_type(child)),
            "struct_expression" => self.infer_struct_expr_type(expression),
            "field_expression" => self.infer_field_expr_type(expression),
            "call_expression" => self.infer_call_expr_type(expression),
            _ => None,
        }
    }

    fn infer_struct_expr_type(&self, expression: Node<'_>) -> Option<String> {
        let raw = text(expression.child_by_field_name("name")?, self.file)?;
        let short = raw.rsplit("::").next().unwrap_or(&raw);
        if short == "Self" {
            self.enclosing_impl
                .as_ref()
                .map(|ctx| ctx.short_type.clone())
        } else {
            Some(short.to_owned())
        }
    }

    fn infer_field_expr_type(&self, expression: Node<'_>) -> Option<String> {
        let base_type = self.infer_expr_type(expression.child_by_field_name("value")?)?;
        let field_name = text(expression.child_by_field_name("field")?, self.file)?;
        let crate_key = &self.graph.functions[self.function_index].crate_key;
        self.rust_index
            .struct_field_types
            .get(&(crate_key.clone(), base_type, field_name))
            .cloned()
    }

    fn infer_call_expr_type(&self, expression: Node<'_>) -> Option<String> {
        let function = unwrap_generic_function(expression.child_by_field_name("function")?);
        let arg_count = expression
            .child_by_field_name("arguments")
            .map(|args| {
                let mut cursor = args.walk();
                args.named_children(&mut cursor).count()
            })
            .unwrap_or(0);
        if function.kind() == "field_expression" {
            return self.infer_method_call_type(function, arg_count);
        }
        let raw_target = text(function, self.file)?;
        let ctx = self.resolve_context();
        if let Some((_, target_index)) = resolve_function(&ctx, &raw_target, arg_count) {
            return self
                .rust_index
                .function_return_types
                .get(&target_index)
                .cloned();
        }
        self.infer_constructor_call_type(&raw_target)
    }

    fn infer_method_call_type(&self, function: Node<'_>, arg_count: usize) -> Option<String> {
        let receiver_type = self.infer_expr_type(function.child_by_field_name("value")?)?;
        let method_name = text(function.child_by_field_name("field")?, self.file)?;
        let ctx = self.resolve_context();
        if let Some((_, target_index)) =
            resolve_method(&ctx, &receiver_type, &method_name, 1 + arg_count)
        {
            return self
                .rust_index
                .function_return_types
                .get(&target_index)
                .cloned();
        }
        matches!(method_name.as_str(), "clone" | "cloned" | "copied").then_some(receiver_type)
    }

    fn infer_constructor_call_type(&self, raw_target: &str) -> Option<String> {
        let (type_part, method_name) = raw_target.rsplit_once("::")?;
        if !matches!(method_name, "new" | "default" | "from" | "with_capacity") {
            return None;
        }
        let short = type_part.rsplit("::").next().unwrap_or(type_part);
        if short == "Self" {
            return self
                .enclosing_impl
                .as_ref()
                .map(|ctx| ctx.short_type.clone());
        }
        short
            .chars()
            .next()
            .is_some_and(char::is_uppercase)
            .then(|| short.to_owned())
    }
}
