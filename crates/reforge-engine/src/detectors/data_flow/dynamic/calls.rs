use super::*;

impl DynamicAnalyzer<'_> {
    pub(super) fn eval_call(&mut self, node: Node<'_>) -> Vec<NodeId> {
        let Some(target_name) = self.direct_call_name(node) else {
            return Vec::new();
        };
        let argument_values = self.call_arguments(node);
        let Some(target_index) = self.resolve_call_target(&target_name) else {
            return Vec::new();
        };
        let parameters = self.graph.functions[target_index].parameter_nodes.clone();
        if parameters.len() != argument_values.len() {
            self.unresolved(format!(
                "argument arity mismatch for {} {target_name}",
                language(self.file)
            ));
            return Vec::new();
        }
        let line = node.start_position().row + 1;
        let call_site = format!(
            "{}:{line}:{}:{}",
            stable_path(self.root, &self.file.file.path),
            self.function_index,
            self.ordinal
        );
        self.connect_call_arguments(&target_name, &argument_values, parameters, line, &call_site);
        vec![self.record_call_result(target_index, &target_name, line, call_site)]
    }

    fn direct_call_name(&mut self, node: Node<'_>) -> Option<String> {
        let function = node
            .child_by_field_name("function")
            .or_else(|| node.child_by_field_name("name"))?;
        if function.kind() != NODE_IDENTIFIER {
            self.unresolved(format!(
                "unsupported {} method or dynamic call",
                language(self.file)
            ));
            self.eval_named_children(node);
            return None;
        }
        node_text(function, self.file)
    }

    fn call_arguments(&mut self, node: Node<'_>) -> Vec<Vec<NodeId>> {
        node.child_by_field_name("arguments")
            .or_else(|| node.child_by_field_name("argument_list"))
            .map(|arguments| {
                let mut cursor = arguments.walk();
                arguments
                    .named_children(&mut cursor)
                    .map(|argument| self.eval_expr(argument))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }

    fn resolve_call_target(&mut self, target_name: &str) -> Option<usize> {
        let lang = language(self.file);
        let imported = self.imports.get(target_name);
        let matches = if let Some(target) = imported {
            self.lookup
                .by_name(lang, &target.exported_name)
                .iter()
                .copied()
                .filter(|&index| {
                    let function = &self.graph.functions[index];
                    function.public && module_matches(&function.module, &target.module_hint)
                })
                .collect::<Vec<_>>()
        } else {
            let current_module = self.graph.functions[self.function_index].module.clone();
            let local_candidates = self
                .lookup
                .by_module_and_name(lang, &current_module, target_name);
            let local = self.closest_lexical_matches(local_candidates);
            if !local.is_empty() {
                local
            } else {
                self.lookup.by_name(lang, target_name).to_vec()
            }
        };
        if matches.len() != 1 {
            self.unresolved(format!(
                "{} {} call target {target_name}",
                if matches.is_empty() {
                    "unresolved"
                } else {
                    "ambiguous"
                },
                lang
            ));
            return None;
        }
        Some(matches[0])
    }

    fn closest_lexical_matches(&self, candidates: &[usize]) -> Vec<usize> {
        let mut local = candidates
            .iter()
            .copied()
            .filter_map(|index| {
                self.lexical_distance(index)
                    .map(|distance| (index, distance))
            })
            .collect::<Vec<_>>();
        local.sort_by_key(|(_, distance)| *distance);
        let Some(closest) = local.first().map(|(_, distance)| *distance) else {
            return Vec::new();
        };
        local
            .into_iter()
            .take_while(|(_, distance)| *distance == closest)
            .map(|(index, _)| index)
            .collect()
    }

    fn lexical_distance(&self, candidate: usize) -> Option<usize> {
        if candidate == self.function_index {
            return Some(0);
        }
        let mut scope = Some(self.function_index);
        let mut distance = 1;
        while let Some(owner) = scope {
            if self.graph.functions[candidate].owner == Some(owner) {
                return Some(distance);
            }
            scope = self.graph.functions[owner].owner;
            distance += 1;
        }
        self.graph.functions[candidate]
            .owner
            .is_none()
            .then_some(distance)
    }

    fn connect_call_arguments(
        &mut self,
        target_name: &str,
        argument_values: &[Vec<NodeId>],
        parameters: Vec<NodeId>,
        line: usize,
        call_site: &str,
    ) {
        for (index, (sources, parameter)) in argument_values.iter().zip(parameters).enumerate() {
            for source in sources {
                self.graph.add_edge(FlowEdge {
                    from: *source,
                    to: parameter,
                    kind: FlowEdgeKind::ArgumentToParameter,
                    resolution: FlowResolution::Exact,
                    path: self.file.file.display_path.clone(),
                    line,
                    name: format!("call {target_name} argument {index}"),
                    call_site: Some(call_site.into()),
                    transition: CallTransition::Enter,
                });
            }
        }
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
