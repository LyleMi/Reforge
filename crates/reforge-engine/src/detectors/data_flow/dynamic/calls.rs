use super::member_calls::{MemberTarget, resolve_member_target};
use super::*;

pub(super) struct CallArgument {
    pub(super) keyword: Option<String>,
    pub(super) values: Vec<NodeId>,
}

impl DynamicAnalyzer<'_> {
    pub(super) fn eval_call(&mut self, node: Node<'_>) -> Vec<NodeId> {
        let Some(function) = node
            .child_by_field_name("function")
            .or_else(|| node.child_by_field_name("name"))
        else {
            return Vec::new();
        };
        let line = node.start_position().row + 1;

        if matches!(function.kind(), "member_expression" | "attribute") {
            return self.eval_member_call(node, function, line);
        }

        if function.kind() != NODE_IDENTIFIER {
            self.unresolved(format!(
                "unsupported {} method or dynamic call",
                language(self.file)
            ));
            self.eval_named_children(node);
            return Vec::new();
        }

        let Some(target_name) = node_text(function, self.file) else {
            return Vec::new();
        };
        let arguments = self.call_arguments(node);
        let Some(target_index) = self.resolve_direct_call_target(&target_name) else {
            let canonical_target = self.canonical_external_direct_target(&target_name);
            let sink_args = flatten_argument_nodes(&arguments, &[]);
            self.record_external_call(canonical_target, target_name, sink_args, line);
            return Vec::new();
        };
        self.connect_resolved_call(&target_name, target_index, &arguments, None, line)
    }

    fn eval_member_call(&mut self, call: Node<'_>, member: Node<'_>, line: usize) -> Vec<NodeId> {
        let arguments = self.call_arguments(call);
        match resolve_member_target(self, member) {
            MemberTarget::Resolved {
                target_name,
                target_index,
                receiver_sources,
            } => self.connect_resolved_call(
                &target_name,
                target_index,
                &arguments,
                receiver_sources.as_deref(),
                line,
            ),
            MemberTarget::Unresolved {
                canonical_target,
                raw_target,
                receiver_sources,
                reason,
            } => {
                let sink_args = flatten_argument_nodes(&arguments, &receiver_sources);
                self.record_external_call(canonical_target, raw_target, sink_args, line);
                self.unresolved(reason);
                Vec::new()
            }
        }
    }

    fn call_arguments(&mut self, node: Node<'_>) -> Vec<CallArgument> {
        let Some(arguments) = node
            .child_by_field_name("arguments")
            .or_else(|| node.child_by_field_name("argument_list"))
        else {
            return Vec::new();
        };
        let mut cursor = arguments.walk();
        arguments
            .named_children(&mut cursor)
            .filter(|argument| argument.kind() != "comment")
            .map(|argument| self.eval_single_argument(argument))
            .collect()
    }

    fn eval_single_argument(&mut self, argument: Node<'_>) -> CallArgument {
        if self.file.family == LanguageFamily::Python && argument.kind() == "keyword_argument" {
            let keyword = argument
                .child_by_field_name("name")
                .and_then(|n| node_text(n, self.file));
            let values = argument
                .child_by_field_name("value")
                .map(|val| self.eval_expr(val))
                .unwrap_or_default();
            return CallArgument { keyword, values };
        }
        CallArgument {
            keyword: None,
            values: self.eval_expr(argument),
        }
    }

    fn resolve_direct_call_target(&mut self, target_name: &str) -> Option<usize> {
        let lang = language(self.file);
        let matches = if let Some(import) = self.imports.get(target_name) {
            self.resolve_imported_direct_target(lang, target_name, import)
        } else {
            let current_module = self.graph.functions[self.function_index].module.clone();
            let local_candidates =
                self.lookup
                    .by_module_and_name(lang, &current_module, target_name);
            self.closest_lexical_matches(local_candidates)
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

    fn resolve_imported_direct_target(
        &self,
        lang: &str,
        target_name: &str,
        import: &ImportTarget,
    ) -> Vec<usize> {
        match &import.kind {
            ImportKind::Named { exported_name } => {
                self.find_exported_in_module(lang, &import.module_hint, exported_name)
            }
            ImportKind::DefaultOrNamespace => {
                let defaults = self
                    .lookup
                    .defaults(lang)
                    .iter()
                    .copied()
                    .filter(|&index| {
                        let function = &self.graph.functions[index];
                        function.public
                            && function.default_export
                            && module_matches(&function.module, &import.module_hint)
                    })
                    .collect::<Vec<_>>();
                if !defaults.is_empty() {
                    defaults
                } else {
                    self.find_exported_in_module(lang, &import.module_hint, target_name)
                }
            }
            ImportKind::Namespace => Vec::new(),
        }
    }

    pub(super) fn find_exported_in_module(
        &self,
        lang: &str,
        module_hint: &str,
        exported_name: &str,
    ) -> Vec<usize> {
        let mut matches = self
            .lookup
            .by_name(lang, exported_name)
            .iter()
            .copied()
            .filter(|&index| {
                let function = &self.graph.functions[index];
                function.public && module_matches(&function.module, module_hint)
            })
            .collect::<Vec<_>>();
        matches.sort_unstable();
        matches.dedup();
        matches
    }

    fn canonical_external_direct_target(&self, target_name: &str) -> String {
        if let Some(import) = self.imports.get(target_name) {
            let is_external = !import.raw_module.is_empty() && !import.raw_module.starts_with('.');
            if is_external {
                return match &import.kind {
                    ImportKind::Named { exported_name } => {
                        format!("{}.{exported_name}", import.raw_module)
                    }
                    ImportKind::DefaultOrNamespace | ImportKind::Namespace => {
                        import.raw_module.clone()
                    }
                };
            }
        }
        target_name.to_owned()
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
}

fn flatten_argument_nodes(arguments: &[CallArgument], receiver: &[NodeId]) -> Vec<NodeId> {
    let mut nodes = receiver.to_vec();
    for arg in arguments {
        nodes.extend(arg.values.iter().copied());
    }
    nodes.sort_unstable();
    nodes.dedup();
    nodes
}
