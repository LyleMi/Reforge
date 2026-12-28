use tree_sitter::Node;

use super::super::NODE_IDENTIFIER;
use super::FunctionAnalyzer;
use super::calls::unwrap_generic_function;
use super::resolution::{resolve_function, resolve_method};
use super::text;
use super::types::{base_type_name, unwrap_result, unwrap_result_or_option};

impl FunctionAnalyzer<'_> {
    pub(super) fn infer_expr_type(&self, expression: Node<'_>) -> Option<String> {
        match expression.kind() {
            "self" => self
                .enclosing_impl
                .as_ref()
                .map(|ctx| ctx.short_type.clone()),
            NODE_IDENTIFIER => {
                text(expression, self.file).and_then(|name| self.resolve_binding_type(&name))
            }
            "reference_expression" => expression
                .child_by_field_name("value")
                .or_else(|| expression.named_child(0))
                .and_then(|child| self.infer_expr_type(child)),
            "parenthesized_expression" | "await_expression" => expression
                .named_child(0)
                .and_then(|child| self.infer_expr_type(child)),
            "try_expression" => expression
                .named_child(0)
                .and_then(|child| self.infer_expr_type(child))
                .map(|ty| unwrap_result_or_option(&ty).unwrap_or(ty)),
            "block" => self.infer_block_type(expression),
            "if_expression" => self.infer_if_type(expression),
            "match_expression" => self.infer_match_type(expression),
            "struct_expression" => self.infer_struct_expr_type(expression),
            "field_expression" => self.infer_field_expr_type(expression),
            "call_expression" => self.infer_call_expr_type(expression),
            _ => None,
        }
    }

    fn infer_block_type(&self, block: Node<'_>) -> Option<String> {
        let mut cursor = block.walk();
        let last = block.named_children(&mut cursor).last()?;
        if matches!(last.kind(), "let_declaration" | "expression_statement") {
            return None;
        }
        self.infer_expr_type(last)
    }

    fn infer_if_type(&self, expression: Node<'_>) -> Option<String> {
        expression
            .child_by_field_name("consequence")
            .and_then(|block| self.infer_block_type(block))
            .or_else(|| {
                expression
                    .child_by_field_name("alternative")
                    .and_then(|alt| {
                        alt.named_child(0)
                            .and_then(|child| self.infer_expr_type(child))
                    })
            })
    }

    fn infer_match_type(&self, expression: Node<'_>) -> Option<String> {
        let body = expression.child_by_field_name("body")?;
        let mut cursor = body.walk();
        for arm in body.named_children(&mut cursor) {
            if arm.kind() == "match_arm"
                && let Some(value) = arm.child_by_field_name("value")
                && let Some(ty) = self.infer_expr_type(value)
            {
                return Some(ty);
            }
        }
        None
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
        let raw_base = self.infer_expr_type(expression.child_by_field_name("value")?)?;
        let base_type = base_type_name(&raw_base).to_owned();
        let field_name = text(expression.child_by_field_name("field")?, self.file)?;
        let crate_key = &self.graph.functions[self.function_index].crate_key;
        if let Some(found) = self.rust_index.struct_field_types.get(&(
            crate_key.clone(),
            base_type.clone(),
            field_name.clone(),
        )) {
            return Some(found.clone());
        }
        let mut matches = self
            .rust_index
            .struct_field_types
            .iter()
            .filter(|((key, ty, field), _)| {
                key != crate_key && ty == &base_type && field == &field_name
            })
            .map(|(_, field_ty)| field_ty.as_str())
            .collect::<Vec<_>>();
        matches.sort_unstable();
        matches.dedup();
        (matches.len() == 1).then(|| matches[0].to_owned())
    }

    fn infer_call_expr_type(&self, expression: Node<'_>) -> Option<String> {
        let function = unwrap_generic_function(expression.child_by_field_name("function")?);
        let args_node = expression.child_by_field_name("arguments");
        let arg_count = args_node
            .map(|args| {
                let mut cursor = args.walk();
                args.named_children(&mut cursor).count()
            })
            .unwrap_or(0);
        if function.kind() == "field_expression" {
            return self.infer_method_call_type(function, args_node, arg_count);
        }
        let raw_target = text(function, self.file)?;
        if matches!(raw_target.as_str(), "Some" | "Option::Some") {
            let inner = args_node
                .and_then(|args| args.named_child(0))
                .and_then(|arg| self.infer_expr_type(arg));
            return Some(match inner {
                Some(ty) => format!("Option<{ty}>"),
                None => "Option".into(),
            });
        }
        if matches!(raw_target.as_str(), "Ok" | "Result::Ok") {
            let inner = args_node
                .and_then(|args| args.named_child(0))
                .and_then(|arg| self.infer_expr_type(arg));
            return Some(match inner {
                Some(ty) => format!("Result<{ty}>"),
                None => "Result".into(),
            });
        }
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

    fn infer_method_call_type(
        &self,
        function: Node<'_>,
        args_node: Option<Node<'_>>,
        arg_count: usize,
    ) -> Option<String> {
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
        match method_name.as_str() {
            "unwrap" | "expect" | "unwrap_or" | "unwrap_or_else" | "unwrap_or_default" => {
                unwrap_result_or_option(&receiver_type).or_else(|| {
                    (method_name == "unwrap_or")
                        .then(|| {
                            args_node
                                .and_then(|args| args.named_child(0))
                                .and_then(|arg| self.infer_expr_type(arg))
                        })
                        .flatten()
                })
            }
            "ok" => unwrap_result(&receiver_type).map(|inner| format!("Option<{inner}>")),
            "clone" | "cloned" | "copied" | "as_ref" | "as_mut" | "as_deref" | "as_deref_mut"
            | "borrow" | "borrow_mut" | "deref" | "deref_mut" | "map_err" | "context"
            | "with_context" | "inspect" | "into_inner" => Some(receiver_type),
            _ => None,
        }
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
