use tree_sitter::Node;

use crate::model::{FlowEdgeKind, FlowNodeKind, FlowResolution};

use super::super::NODE_IDENTIFIER;
use super::super::model::{CallTransition, FlowEdge, NodeId};
use super::FunctionAnalyzer;
use super::resolution::{resolve_function, resolve_method};
use super::{dedup, text};

struct ResolvedCallSite {
    target: String,
    target_index: usize,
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
