use super::*;

#[derive(Debug, Default)]
pub(super) struct DynamicFunctionIndex {
    by_lang_and_name: BTreeMap<(String, String), Vec<usize>>,
    by_lang_module_and_name: BTreeMap<(String, String, String), Vec<usize>>,
}

impl DynamicFunctionIndex {
    pub(super) fn register(
        &mut self,
        language: &str,
        module: &str,
        simple_name: &str,
        function_index: usize,
    ) {
        self.by_lang_and_name
            .entry((language.to_owned(), simple_name.to_owned()))
            .or_default()
            .push(function_index);
        self.by_lang_module_and_name
            .entry((
                language.to_owned(),
                module.to_owned(),
                simple_name.to_owned(),
            ))
            .or_default()
            .push(function_index);
    }

    pub(super) fn by_name(&self, language: &str, simple_name: &str) -> &[usize] {
        self.by_lang_and_name
            .get(&(language.to_owned(), simple_name.to_owned()))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(super) fn by_module_and_name(
        &self,
        language: &str,
        module: &str,
        simple_name: &str,
    ) -> &[usize] {
        self.by_lang_module_and_name
            .get(&(
                language.to_owned(),
                module.to_owned(),
                simple_name.to_owned(),
            ))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

pub(super) struct IndexTarget<'a> {
    pub graph: &'a mut FlowGraph,
    pub indexed: &'a mut Vec<IndexedFunction>,
    pub lookup: &'a mut DynamicFunctionIndex,
}

struct ParameterIdentity<'a> {
    module: &'a str,
    symbol: &'a str,
    id_prefix: &'a str,
}

pub(super) struct FunctionIndexer<'a, 'b> {
    root: &'a Path,
    file_index: usize,
    file: &'a ParsedSourceFile,
    target: &'b mut IndexTarget<'a>,
    symbol_counts: BTreeMap<String, usize>,
}

impl<'a, 'b> FunctionIndexer<'a, 'b> {
    pub(super) fn new(
        root: &'a Path,
        file_index: usize,
        file: &'a ParsedSourceFile,
        target: &'b mut IndexTarget<'a>,
    ) -> Self {
        Self {
            root,
            file_index,
            file,
            target,
            symbol_counts: BTreeMap::new(),
        }
    }

    pub(super) fn index(&mut self, node: Node<'_>) {
        self.index_with_owner(node, None);
    }

    fn index_with_owner(&mut self, node: Node<'_>, owner: Option<usize>) {
        if let Some(parts) = function_parts(node, self.file) {
            let module = stable_path(self.root, &self.file.file.path);
            let language = language(self.file);
            let qualified_name = owner.map_or_else(
                || parts.name.clone(),
                |owner| {
                    format!(
                        "{}::{}",
                        self.target.graph.functions[owner]
                            .symbol
                            .split_once("::")
                            .map(|(_, name)| name)
                            .unwrap_or(&self.target.graph.functions[owner].symbol),
                        parts.name
                    )
                },
            );
            let symbol = format!("{language}:{module}::{qualified_name}");
            let occurrence = self.symbol_counts.entry(symbol.clone()).or_insert(0);
            let id_prefix = if *occurrence == 0 {
                symbol.clone()
            } else {
                format!("{symbol}#{}", *occurrence)
            };
            *occurrence += 1;
            let identity = ParameterIdentity {
                module: &module,
                symbol: &symbol,
                id_prefix: &id_prefix,
            };
            let parameters =
                index_parameters(self.file, parts.parameters, &identity, self.target.graph);
            let return_node = add_location(
                self.target.graph,
                FlowLocation {
                    id: format!("flow:{language}:{module}:{id_prefix}:return"),
                    kind: FlowNodeKind::Return,
                    language: language.into(),
                    path: self.file.file.display_path.clone(),
                    line: node.start_position().row + 1,
                    function: symbol.clone(),
                    module: module.clone(),
                    name: "return".into(),
                },
            );
            let function_index = self.target.graph.functions.len();
            self.target.graph.functions.push(FunctionRecord {
                symbol,
                public: owner.is_none() && parts.public,
                owner,
                crate_key: language.into(),
                module: module.clone(),
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
                parameter_nodes: parameters.clone(),
                parameter_groups: parameters.iter().map(|node| vec![*node]).collect(),
                parameter_groups_exact: vec![true; parameters.len()],
                return_node,
            });
            self.target
                .lookup
                .register(language, &module, &parts.name, function_index);
            self.target.indexed.push(IndexedFunction {
                file_index: self.file_index,
                function_index,
                id_prefix,
                node_start: node.start_byte(),
                node_end: node.end_byte(),
                node_kind: node.kind().to_owned(),
                body_start: parts.body.start_byte(),
                body_end: parts.body.end_byte(),
                body_kind: parts.body.kind().to_owned(),
            });
            self.index_children(parts.body, Some(function_index));
            return;
        }

        self.index_children(node, owner);
    }

    fn index_children(&mut self, node: Node<'_>, owner: Option<usize>) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.index_with_owner(child, owner);
        }
    }
}

struct FunctionParts<'tree> {
    name: String,
    parameters: Node<'tree>,
    body: Node<'tree>,
    public: bool,
}

fn function_parts<'tree>(
    node: Node<'tree>,
    file: &ParsedSourceFile,
) -> Option<FunctionParts<'tree>> {
    match file.family {
        LanguageFamily::JavaScriptTypeScript
            if matches!(
                node.kind(),
                "function_declaration" | "generator_function_declaration"
            ) =>
        {
            let name = node_text(node.child_by_field_name("name")?, file)?;
            Some(FunctionParts {
                public: has_export_ancestor(node),
                name,
                parameters: node.child_by_field_name("parameters")?,
                body: node.child_by_field_name("body")?,
            })
        }
        LanguageFamily::JavaScriptTypeScript if node.kind() == "variable_declarator" => {
            let value = node.child_by_field_name("value")?;
            if !matches!(
                value.kind(),
                "arrow_function" | "function_expression" | "generator_function"
            ) {
                return None;
            }
            Some(FunctionParts {
                public: has_export_ancestor(node),
                name: node_text(node.child_by_field_name("name")?, file)?,
                parameters: value.child_by_field_name("parameters")?,
                body: value.child_by_field_name("body")?,
            })
        }
        LanguageFamily::Python if node.kind() == "function_definition" => {
            let name = node_text(node.child_by_field_name("name")?, file)?;
            Some(FunctionParts {
                public: !name.starts_with('_'),
                name,
                parameters: node.child_by_field_name("parameters")?,
                body: node.child_by_field_name("body")?,
            })
        }
        _ => None,
    }
}

fn has_export_ancestor(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        if parent.kind() == "export_statement" {
            return true;
        }
        if matches!(parent.kind(), "program" | "module") {
            break;
        }
        node = parent;
    }
    false
}

fn index_parameters(
    file: &ParsedSourceFile,
    parameters: Node<'_>,
    identity: &ParameterIdentity<'_>,
    graph: &mut FlowGraph,
) -> Vec<NodeId> {
    let mut names = Vec::new();
    collect_parameter_names(parameters, file, &mut names);
    names
        .into_iter()
        .enumerate()
        .map(|(ordinal, (name, line))| {
            add_location(
                graph,
                FlowLocation {
                    id: format!(
                        "flow:{}:{}:{}:param-{ordinal}",
                        language(file),
                        identity.module,
                        identity.id_prefix
                    ),
                    kind: FlowNodeKind::Parameter,
                    language: language(file).into(),
                    path: file.file.display_path.clone(),
                    line,
                    function: identity.symbol.into(),
                    module: identity.module.into(),
                    name,
                },
            )
        })
        .collect()
}

fn collect_parameter_names(
    node: Node<'_>,
    file: &ParsedSourceFile,
    output: &mut Vec<(String, usize)>,
) {
    if matches!(
        node.kind(),
        NODE_IDENTIFIER | "shorthand_property_identifier_pattern"
    ) {
        if let Some(name) = node_text(node, file) {
            output.push((name, node.start_position().row + 1));
        }
        return;
    }
    if matches!(
        node.kind(),
        "type_annotation" | "type" | "comment" | "string"
    ) {
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_parameter_names(child, file, output);
    }
}
