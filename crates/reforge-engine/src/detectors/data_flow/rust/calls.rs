use tree_sitter::Node;

use crate::model::{FlowEdgeKind, FlowNodeKind, FlowResolution};

use super::super::NODE_IDENTIFIER;
use super::super::model::{CallTransition, ExternalCallSite, FlowEdge, NodeId};
use super::FunctionAnalyzer;
use super::closures::{eval_closure_with_args, find_node_by_span};
use super::resolution::{expand_external_call_target, resolve_function};
use super::stdlib::{is_known_constructor, is_known_conversion_call, is_known_noop_or_destructor};
use super::{ResolvedCallSite, dedup, text, unwrap_parens};

struct UnresolvedCallSite<'a> {
    raw_target: &'a str,
    argument_nodes: Vec<NodeId>,
    arg_sources: Vec<Vec<NodeId>>,
    line: usize,
    call_ordinal: usize,
}

impl FunctionAnalyzer<'_> {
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

        let unwrapped_fn = unwrap_parens(function);
        if unwrapped_fn.kind() == "closure_expression" {
            let (_, arg_sources, arg_types) =
                self.eval_call_arguments_with_types(call, call_ordinal);
            return eval_closure_with_args(self, unwrapped_fn, &arg_sources, &arg_types);
        }

        let (argument_nodes, arg_sources, arg_types) =
            self.eval_call_arguments_with_types(call, call_ordinal);
        if !matches!(function.kind(), NODE_IDENTIFIER | "scoped_identifier") {
            self.unresolved("unsupported Rust method or function-value call");
            return Vec::new();
        }
        let Some(raw_target) = text(function, self.file) else {
            return Vec::new();
        };

        if function.kind() == NODE_IDENTIFIER
            && let Some((start, end)) = self.resolve_local_closure(&raw_target)
            && let Some(closure_node) =
                find_node_by_span(self.file.tree.root_node(), start, end, "closure_expression")
        {
            return eval_closure_with_args(self, closure_node, &arg_sources, &arg_types);
        }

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

        self.handle_unresolved_direct_call(UnresolvedCallSite {
            raw_target: &raw_target,
            argument_nodes,
            arg_sources,
            line,
            call_ordinal,
        })
    }

    fn handle_unresolved_direct_call(&mut self, call: UnresolvedCallSite<'_>) -> Vec<NodeId> {
        let canonical_target = {
            let ctx = self.resolve_context();
            expand_external_call_target(&ctx, call.raw_target)
        };
        self.record_external_call(
            canonical_target,
            call.raw_target.to_owned(),
            call.argument_nodes,
            call.line,
            call.call_ordinal,
        );

        let carried = dedup(call.arg_sources.into_iter().flatten().collect());
        if is_known_constructor(call.raw_target) {
            return if carried.is_empty() {
                Vec::new()
            } else {
                self.emit_construction(&carried, call.line, call.raw_target)
            };
        }
        if is_known_conversion_call(call.raw_target) {
            return if carried.is_empty() {
                Vec::new()
            } else {
                self.emit_transformation(
                    &carried,
                    call.line,
                    &format!("convert via {}", call.raw_target),
                )
            };
        }
        if is_known_noop_or_destructor(call.raw_target) {
            return Vec::new();
        }
        self.unresolved(format!("unresolved Rust call {}", call.raw_target));
        Vec::new()
    }

    pub(super) fn record_external_call(
        &mut self,
        target: String,
        raw_target: String,
        argument_nodes: Vec<NodeId>,
        line: usize,
        call_ordinal: usize,
    ) {
        let function = &self.graph.functions[self.function_index];
        self.graph.external_calls.push(ExternalCallSite {
            language: "rust".into(),
            target,
            raw_target,
            argument_nodes,
            caller_path: self.file.file.display_path.clone(),
            stable_path: self.stable_path.clone(),
            caller_module: function.module.clone(),
            caller_function: function.symbol.clone(),
            line,
            call_ordinal,
        });
    }

    pub(super) fn eval_call_arguments_with_types(
        &mut self,
        call: Node<'_>,
        call_ordinal: usize,
    ) -> (Vec<NodeId>, Vec<Vec<NodeId>>, Vec<Option<String>>) {
        let mut argument_nodes = Vec::new();
        let mut argument_sources = Vec::new();
        let mut argument_types = Vec::new();
        if let Some(arguments) = call.child_by_field_name("arguments") {
            let mut cursor = arguments.walk();
            for (index, argument) in arguments.named_children(&mut cursor).enumerate() {
                let arg_type = self.infer_expr_type(argument);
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
                argument_types.push(arg_type);
            }
        }
        (argument_nodes, argument_sources, argument_types)
    }

    pub(super) fn record_resolved_call(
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
}

pub(super) fn unwrap_generic_function(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "generic_function" {
        if let Some(inner) = node.child_by_field_name("function") {
            node = inner;
        } else {
            break;
        }
    }
    node
}
