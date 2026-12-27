use crate::model::{FlowEdgeKind, FlowLocation, FlowNodeKind};

use super::FunctionAnalyzer;
use super::super::model::NodeId;
use super::resolution::ResolveContext;

impl FunctionAnalyzer<'_> {
    pub(super) fn resolve_context(&self) -> ResolveContext<'_> {
        let function = &self.graph.functions[self.function_index];
        ResolveContext {
            crate_key: &function.crate_key,
            module: &function.module,
            enclosing_impl: self.enclosing_impl.as_ref(),
            graph: self.graph,
            rust_index: self.rust_index,
        }
    }

    pub(super) fn emit_transformation(
        &mut self,
        sources: &[NodeId],
        line: usize,
        label: &str,
    ) -> Vec<NodeId> {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        let node = self.add_node(
            FlowNodeKind::Local,
            line,
            label,
            &format!("transform-{ordinal}"),
        );
        self.connect_sources_kind(
            sources,
            node,
            FlowEdgeKind::Transformation,
            line,
            label.to_owned(),
        );
        vec![node]
    }

    pub(super) fn emit_construction(
        &mut self,
        sources: &[NodeId],
        line: usize,
        label: &str,
    ) -> Vec<NodeId> {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        let node = self.add_node(
            FlowNodeKind::Local,
            line,
            label,
            &format!("construct-{ordinal}"),
        );
        self.connect_sources_kind(
            sources,
            node,
            FlowEdgeKind::Construction,
            line,
            format!("construct {label}"),
        );
        vec![node]
    }

    pub(super) fn new_local(&mut self, name: &str, line: usize) -> NodeId {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        self.add_node(FlowNodeKind::Local, line, name, &format!("local-{ordinal}"))
    }

    pub(super) fn add_node(
        &mut self,
        kind: FlowNodeKind,
        line: usize,
        name: &str,
        suffix: &str,
    ) -> NodeId {
        let function = &self.graph.functions[self.function_index];
        let id = self.graph.nodes.len();
        self.graph.nodes.push(FlowLocation {
            id: format!("flow:{}:{}:{}", self.stable_path, function.symbol, suffix),
            kind,
            language: "rust".into(),
            path: self.file.file.display_path.clone(),
            line,
            function: function.symbol.clone(),
            module: function.module.clone(),
            name: name.to_string(),
        });
        id
    }

    pub(super) fn connect_sources(
        &mut self,
        sources: &[NodeId],
        target: NodeId,
        line: usize,
        name: String,
    ) {
        self.connect_sources_kind(sources, target, FlowEdgeKind::Assignment, line, name);
    }

    pub(super) fn connect_sources_kind(
        &mut self,
        sources: &[NodeId],
        target: NodeId,
        kind: FlowEdgeKind,
        line: usize,
        name: String,
    ) {
        self.graph.connect_sources(
            sources,
            target,
            kind,
            (&self.file.file.display_path, line, &name),
        );
    }

    pub(super) fn unresolved(&mut self, reason: impl Into<String>) {
        let symbol = self.graph.functions[self.function_index].symbol.clone();
        self.graph.unresolved_in_function("rust", &symbol, reason);
    }

    pub(super) fn resolve_binding(&self, name: &str) -> Option<Vec<NodeId>> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    pub(super) fn replace_binding(&mut self, name: &str, node: NodeId) {
        if let Some(scope) = self
            .scopes
            .iter_mut()
            .rev()
            .find(|scope| scope.contains_key(name))
        {
            scope.insert(name.to_string(), vec![node]);
        }
    }

    pub(super) fn resolve_binding_type(&self, name: &str) -> Option<String> {
        self.binding_types
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    pub(super) fn replace_binding_type(&mut self, name: &str, ty: String) {
        if let Some(scope) = self
            .binding_types
            .iter_mut()
            .rev()
            .find(|scope| scope.contains_key(name))
        {
            scope.insert(name.to_string(), ty);
        } else if let Some(scope) = self.binding_types.last_mut() {
            scope.insert(name.to_string(), ty);
        }
    }

    pub(super) fn resolve_local_closure(&self, name: &str) -> Option<(usize, usize)> {
        self.local_closures
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }
}
