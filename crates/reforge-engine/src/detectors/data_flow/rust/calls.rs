use tree_sitter::Node;

use crate::model::{FlowEdgeKind, FlowNodeKind, FlowResolution};

use super::super::NODE_IDENTIFIER;
use super::super::model::{CallTransition, FlowEdge, NodeId};
use super::analysis::FunctionAnalyzer;
use super::resolution::{ResolveContext, resolve_function, resolve_method};
use super::{dedup, text};

struct ResolvedCallSite {
    target: String,
    target_index: usize,
    line: usize,
    call_ordinal: usize,
}

impl FunctionAnalyzer<'_> {
    fn resolve_context(&self) -> ResolveContext<'_> {
        let function = &self.graph.functions[self.function_index];
        ResolveContext {
            crate_key: &function.crate_key,
            module: &function.module,
            enclosing_impl: self.enclosing_impl.as_ref(),
            graph: self.graph,
            rust_index: self.rust_index,
        }
    }

    pub(super) fn eval_call(&mut self, call: Node<'_>) -> Vec<NodeId> {
        let Some(raw_function) = call.child_by_field_name("function") else {
            return Vec::new();
        };
        let function = unwrap_generic_function(raw_function);
        let line = call.start_position().row + 1;
        let call_ordinal = self.ordinal;
        self.ordinal += 1;

        if function.kind() == "field_expression" {
            return self.eval_method_call(function, call, line, call_ordinal);
        }

        let (argument_nodes, arg_sources) = self.eval_call_arguments(call, call_ordinal);
        if !matches!(function.kind(), NODE_IDENTIFIER | "scoped_identifier") {
            self.unresolved("unsupported Rust method or function-value call");
            return Vec::new();
        }
        let Some(raw_target) = text(function, self.file) else {
            return Vec::new();
        };
        let resolved = {
            let ctx = self.resolve_context();
            resolve_function(&ctx, &raw_target, argument_nodes.len())
        };
        if let Some((target, target_index)) = resolved {
            let site = ResolvedCallSite {
                target,
                target_index,
                line,
                call_ordinal,
            };
            return self.record_resolved_call(&site, argument_nodes);
        }

        let carried = dedup(arg_sources.into_iter().flatten().collect());
        if is_known_constructor(&raw_target) {
            return if carried.is_empty() {
                Vec::new()
            } else {
                self.emit_construction(&carried, line, &raw_target)
            };
        }
        if is_known_conversion_call(&raw_target) {
            return if carried.is_empty() {
                Vec::new()
            } else {
                self.emit_transformation(&carried, line, &format!("convert via {raw_target}"))
            };
        }

        self.unresolved(format!("unresolved Rust call {raw_target}"));
        Vec::new()
    }

    fn eval_method_call(
        &mut self,
        function: Node<'_>,
        call: Node<'_>,
        line: usize,
        call_ordinal: usize,
    ) -> Vec<NodeId> {
        let Some(receiver_node) = function.child_by_field_name("value") else {
            return Vec::new();
        };
        let Some(method_name) = function
            .child_by_field_name("field")
            .and_then(|field| text(field, self.file))
        else {
            return Vec::new();
        };
        let receiver_sources = self.eval_expr(receiver_node);
        let receiver_type = self.infer_expr_type(receiver_node);
        let (explicit_arg_nodes, explicit_arg_sources) =
            self.eval_call_arguments(call, call_ordinal);

        let resolved = receiver_type.and_then(|ty| {
            let ctx = self.resolve_context();
            resolve_method(&ctx, &ty, &method_name, 1 + explicit_arg_nodes.len())
        });
        if let Some((target, target_index)) = resolved {
            let receiver_arg = self.add_node(
                FlowNodeKind::Argument,
                receiver_node.start_position().row + 1,
                "receiver",
                &format!("arg-{call_ordinal}-self"),
            );
            self.connect_sources(
                &receiver_sources,
                receiver_arg,
                receiver_node.start_position().row + 1,
                "receiver".into(),
            );
            let mut all_args = Vec::with_capacity(1 + explicit_arg_nodes.len());
            all_args.push(receiver_arg);
            all_args.extend(explicit_arg_nodes);
            let site = ResolvedCallSite {
                target,
                target_index,
                line,
                call_ordinal,
            };
            return self.record_resolved_call(&site, all_args);
        }

        if is_known_conversion_method(&method_name) {
            if receiver_sources.is_empty() {
                return Vec::new();
            }
            let mut combined = receiver_sources;
            for sources in explicit_arg_sources {
                combined.extend(sources);
            }
            let combined = dedup(combined);
            return self.emit_transformation(
                &combined,
                line,
                &format!("convert via .{method_name}"),
            );
        }

        self.unresolved(format!("unresolved Rust method {method_name}"));
        Vec::new()
    }

    fn eval_call_arguments(
        &mut self,
        call: Node<'_>,
        call_ordinal: usize,
    ) -> (Vec<NodeId>, Vec<Vec<NodeId>>) {
        let mut argument_nodes = Vec::new();
        let mut argument_sources = Vec::new();
        if let Some(arguments) = call.child_by_field_name("arguments") {
            let mut cursor = arguments.walk();
            for (index, argument) in arguments.named_children(&mut cursor).enumerate() {
                let sources = self.eval_expr(argument);
                let node = self.add_node(
                    FlowNodeKind::Argument,
                    argument.start_position().row + 1,
                    &format!("argument {index}"),
                    &format!("arg-{call_ordinal}-{index}"),
                );
                self.connect_sources(
                    &sources,
                    node,
                    argument.start_position().row + 1,
                    format!("argument {index}"),
                );
                argument_nodes.push(node);
                argument_sources.push(sources);
            }
        }
        (argument_nodes, argument_sources)
    }

    fn record_resolved_call(
        &mut self,
        site: &ResolvedCallSite,
        argument_nodes: Vec<NodeId>,
    ) -> Vec<NodeId> {
        let call_site = format!(
            "{}:{}:{}:{}",
            self.stable_path, site.line, self.function_index, site.call_ordinal
        );
        let parameter_groups = self.graph.functions[site.target_index]
            .parameter_groups
            .clone();
        let parameter_groups_exact = self.graph.functions[site.target_index]
            .parameter_groups_exact
            .clone();
        if argument_nodes.len() != parameter_groups.len() {
            self.unresolved(format!("argument arity mismatch for {}", site.target));
            return Vec::new();
        }
        for (index, (argument, parameters)) in argument_nodes
            .iter()
            .copied()
            .zip(parameter_groups)
            .enumerate()
        {
            if !parameter_groups_exact[index] {
                self.unresolved(format!(
                    "unsupported destructured parameter for {}",
                    site.target
                ));
                continue;
            }
            for parameter in parameters {
                self.graph.add_edge(FlowEdge {
                    from: argument,
                    to: parameter,
                    kind: FlowEdgeKind::ArgumentToParameter,
                    resolution: FlowResolution::Exact,
                    path: self.file.file.display_path.clone(),
                    line: site.line,
                    name: format!("call {} argument {index}", site.target),
                    call_site: Some(call_site.clone()),
                    transition: CallTransition::Enter,
                });
            }
        }
        let result = self.add_node(
            FlowNodeKind::CallResult,
            site.line,
            &format!("result of {}", site.target),
            &format!("result-{}", site.call_ordinal),
        );
        let return_node = self.graph.functions[site.target_index].return_node;
        self.graph.add_edge(FlowEdge {
            from: return_node,
            to: result,
            kind: FlowEdgeKind::ReturnToResult,
            resolution: FlowResolution::Exact,
            path: self.file.file.display_path.clone(),
            line: site.line,
            name: format!("return from {}", site.target),
            call_site: Some(call_site),
            transition: CallTransition::Return,
        });
        vec![result]
    }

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

fn unwrap_generic_function(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "generic_function" {
        if let Some(inner) = node.child_by_field_name("function") {
            node = inner;
        } else {
            break;
        }
    }
    node
}

fn is_known_constructor(raw_target: &str) -> bool {
    matches!(
        raw_target,
        "Some"
            | "Ok"
            | "Err"
            | "Option::Some"
            | "Result::Ok"
            | "Result::Err"
            | "Box::new"
            | "Arc::new"
            | "Rc::new"
            | "RefCell::new"
            | "Cell::new"
            | "Mutex::new"
            | "RwLock::new"
            | "Pin::new"
            | "Cow::Owned"
            | "Cow::Borrowed"
            | "Vec::new"
            | "Vec::from"
            | "Vec::with_capacity"
            | "String::new"
            | "BTreeMap::new"
            | "BTreeMap::from"
            | "BTreeSet::new"
            | "BTreeSet::from"
            | "HashMap::new"
            | "HashMap::from"
            | "HashSet::new"
            | "HashSet::from"
            | "VecDeque::new"
            | "VecDeque::from"
    )
}

fn is_known_conversion_call(raw_target: &str) -> bool {
    matches!(
        raw_target,
        "String::from"
            | "String::from_utf8"
            | "String::from_utf8_lossy"
            | "PathBuf::from"
            | "OsString::from"
            | "Path::new"
            | "From::from"
            | "Into::into"
            | "ToString::to_string"
            | "TryFrom::try_from"
            | "TryInto::try_into"
    )
}

fn is_known_conversion_method(method_name: &str) -> bool {
    matches!(
        method_name,
        "into"
            | "to_string"
            | "to_owned"
            | "to_path_buf"
            | "to_lowercase"
            | "to_uppercase"
            | "as_str"
            | "as_bytes"
            | "as_path"
            | "as_ref"
            | "as_mut"
            | "as_deref"
            | "clone"
            | "cloned"
            | "copied"
            | "unwrap"
            | "expect"
            | "ok"
            | "err"
    )
}
