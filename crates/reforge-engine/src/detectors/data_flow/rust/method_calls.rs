use tree_sitter::Node;

use crate::model::FlowNodeKind;

use super::super::model::NodeId;
use super::FunctionAnalyzer;
use super::closures::{CombinatorSite, try_eval_combinator_method};
use super::resolution::{base_type_name, expand_external_call_target, resolve_method};
use super::stdlib::{
    is_known_conversion_method, is_known_forwarding_method, is_known_query_method,
};
use super::{ResolvedCallSite, dedup, text};

impl FunctionAnalyzer<'_> {
    pub(super) fn eval_method_call(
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
        let comb_site = CombinatorSite {
            method_name: &method_name,
            receiver_sources: &receiver_sources,
            receiver_type: receiver_type.as_deref(),
            line,
            call_ordinal,
        };
        if let Some(result) = try_eval_combinator_method(self, call, &comb_site) {
            return result;
        }

        let (explicit_arg_nodes, explicit_arg_sources, _) =
            self.eval_call_arguments_with_types(call, call_ordinal);
        let resolved = receiver_type.as_deref().and_then(|ty| {
            let ctx = self.resolve_context();
            resolve_method(&ctx, ty, &method_name, 1 + explicit_arg_nodes.len())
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

        let canonical_target = self.canonical_external_method_target(
            receiver_node,
            receiver_type.as_deref(),
            &method_name,
        );
        let mut sink_args = receiver_sources.clone();
        sink_args.extend(explicit_arg_nodes.iter().copied());
        self.record_external_call(
            canonical_target,
            method_name.clone(),
            dedup(sink_args),
            line,
            call_ordinal,
        );
        self.eval_known_stdlib_method(&method_name, receiver_sources, explicit_arg_sources, line)
    }

    fn canonical_external_method_target(
        &self,
        receiver_node: Node<'_>,
        receiver_type: Option<&str>,
        method_name: &str,
    ) -> String {
        match receiver_type {
            Some(ty) => {
                let short = base_type_name(ty);
                let expanded = {
                    let ctx = self.resolve_context();
                    expand_external_call_target(&ctx, short)
                };
                format!("{expanded}::{method_name}")
            }
            None => text(receiver_node, self.file)
                .filter(|raw| !raw.contains('\n') && raw.len() <= 80)
                .map(|raw| format!("{raw}.{method_name}"))
                .unwrap_or_else(|| method_name.to_owned()),
        }
    }

    fn eval_known_stdlib_method(
        &mut self,
        method_name: &str,
        receiver_sources: Vec<NodeId>,
        explicit_arg_sources: Vec<Vec<NodeId>>,
        line: usize,
    ) -> Vec<NodeId> {
        if is_known_query_method(method_name) {
            return Vec::new();
        }
        if is_known_forwarding_method(method_name) {
            let mut combined = receiver_sources;
            for sources in explicit_arg_sources {
                combined.extend(sources);
            }
            return dedup(combined);
        }
        if is_known_conversion_method(method_name) {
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
}
