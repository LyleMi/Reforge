use super::calls::CallArgument;
use super::*;

type KeywordArg<'a> = (&'a str, &'a [NodeId]);
type SplitCallArguments<'a> = (Vec<Vec<NodeId>>, Vec<KeywordArg<'a>>);

struct CallEdgeTarget<'a> {
    target_name: &'a str,
    line: usize,
    call_site: &'a str,
}

impl DynamicAnalyzer<'_> {
    pub(super) fn connect_resolved_call(
        &mut self,
        target_name: &str,
        target_index: usize,
        arguments: &[CallArgument],
        receiver_sources: Option<&[NodeId]>,
        line: usize,
    ) -> Vec<NodeId> {
        let target_fn = &self.graph.functions[target_index];
        let parameter_groups = target_fn.parameter_groups.clone();
        let min_arity = target_fn.min_arity;
        let variadic = target_fn.variadic;

        let (positional, keyword_args) =
            self.split_call_arguments(arguments, receiver_sources, &parameter_groups);
        let total_supplied = positional.len() + keyword_args.len();
        if total_supplied < min_arity || (!variadic && total_supplied > parameter_groups.len()) {
            self.unresolved(format!(
                "argument arity mismatch for {} {target_name}",
                language(self.file)
            ));
            return Vec::new();
        }

        let call_site = format!(
            "{}:{line}:{}:{}",
            stable_path(self.root, &self.file.file.path),
            self.function_index,
            self.ordinal
        );
        let target = CallEdgeTarget {
            target_name,
            line,
            call_site: &call_site,
        };
        self.bind_positional_arguments(&target, &positional, &parameter_groups, variadic);
        self.bind_keyword_arguments(
            &target,
            positional.len(),
            &keyword_args,
            &parameter_groups,
            variadic,
        );
        vec![self.record_call_result(target_index, target_name, line, call_site)]
    }

    fn split_call_arguments<'a>(
        &self,
        arguments: &'a [CallArgument],
        receiver_sources: Option<&[NodeId]>,
        parameter_groups: &[Vec<NodeId>],
    ) -> SplitCallArguments<'a> {
        let mut positional = Vec::new();
        if let Some(recv) = receiver_sources
            && parameter_groups
                .first()
                .and_then(|group| group.first())
                .is_some_and(|&node| matches!(self.graph.nodes[node].name.as_str(), "self" | "cls"))
        {
            positional.push(recv.to_vec());
        }
        let mut keyword_args = Vec::new();
        for arg in arguments {
            if let Some(kw) = &arg.keyword {
                keyword_args.push((kw.as_str(), arg.values.as_slice()));
            } else {
                positional.push(arg.values.clone());
            }
        }
        (positional, keyword_args)
    }

    fn bind_positional_arguments(
        &mut self,
        target: &CallEdgeTarget<'_>,
        positional: &[Vec<NodeId>],
        parameter_groups: &[Vec<NodeId>],
        variadic: bool,
    ) {
        for (index, sources) in positional.iter().enumerate() {
            let group_index = if index < parameter_groups.len() {
                index
            } else if variadic && !parameter_groups.is_empty() {
                parameter_groups.len() - 1
            } else {
                break;
            };
            self.connect_argument_to_group(target, index, sources, &parameter_groups[group_index]);
        }
    }

    fn bind_keyword_arguments(
        &mut self,
        target: &CallEdgeTarget<'_>,
        positional_count: usize,
        keyword_args: &[KeywordArg<'_>],
        parameter_groups: &[Vec<NodeId>],
        variadic: bool,
    ) {
        for (kw_index, &(kw_name, sources)) in keyword_args.iter().enumerate() {
            let matched = parameter_groups
                .iter()
                .find(|group| {
                    group
                        .iter()
                        .any(|&node| self.graph.nodes[node].name == kw_name)
                })
                .or_else(|| variadic.then(|| parameter_groups.last()).flatten());
            if let Some(group) = matched {
                self.connect_argument_to_group(target, positional_count + kw_index, sources, group);
            }
        }
    }

    fn connect_argument_to_group(
        &mut self,
        target: &CallEdgeTarget<'_>,
        arg_index: usize,
        sources: &[NodeId],
        parameters: &[NodeId],
    ) {
        for &parameter in parameters {
            for &source in sources {
                self.graph.add_edge(FlowEdge {
                    from: source,
                    to: parameter,
                    kind: FlowEdgeKind::ArgumentToParameter,
                    resolution: FlowResolution::Exact,
                    path: self.file.file.display_path.clone(),
                    line: target.line,
                    name: format!("call {} argument {arg_index}", target.target_name),
                    call_site: Some(target.call_site.into()),
                    transition: CallTransition::Enter,
                });
            }
        }
    }

    pub(super) fn record_external_call(
        &mut self,
        target: String,
        raw_target: String,
        argument_nodes: Vec<NodeId>,
        line: usize,
    ) {
        if target.is_empty() && raw_target.is_empty() {
            return;
        }
        let call_ordinal = self.ordinal;
        self.ordinal += 1;
        let function = &self.graph.functions[self.function_index];
        self.graph.external_calls.push(ExternalCallSite {
            language: language(self.file).into(),
            target,
            raw_target,
            argument_nodes,
            caller_path: self.file.file.display_path.clone(),
            stable_path: stable_path(self.root, &self.file.file.path),
            caller_module: function.module.clone(),
            caller_function: function.symbol.clone(),
            line,
            call_ordinal,
        });
    }

    fn record_call_result(
        &mut self,
        target_index: usize,
        target_name: &str,
        line: usize,
        call_site: String,
    ) -> NodeId {
        let result = self.add_node(
            FlowNodeKind::CallResult,
            line,
            &format!("result of {target_name}"),
            "result",
        );
        self.graph.add_edge(FlowEdge {
            from: self.graph.functions[target_index].return_node,
            to: result,
            kind: FlowEdgeKind::ReturnToResult,
            resolution: FlowResolution::Exact,
            path: self.file.file.display_path.clone(),
            line,
            name: format!("return from {target_name}"),
            call_site: Some(call_site),
            transition: CallTransition::Return,
        });
        result
    }
}
