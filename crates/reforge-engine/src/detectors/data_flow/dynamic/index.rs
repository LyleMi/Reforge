use super::exports::{
    FileExportInfo, collect_js_exports, export_flags, has_default_export_keyword,
};
use super::params::{ParameterIdentity, index_parameters};
use super::*;

#[derive(Debug, Default)]
pub(super) struct DynamicFunctionIndex {
    by_lang_and_name: BTreeMap<(String, String), Vec<usize>>,
    by_lang_module_and_name: BTreeMap<(String, String, String), Vec<usize>>,
    by_lang_and_default: BTreeMap<String, Vec<usize>>,
    by_lang_module_class_and_name: BTreeMap<(String, String, String, String), Vec<usize>>,
}

pub(super) struct RegisteredFunction<'a> {
    pub language: &'a str,
    pub module: &'a str,
    pub simple_name: &'a str,
    pub export_aliases: &'a [String],
    pub is_default: bool,
    pub function_index: usize,
}

impl DynamicFunctionIndex {
    pub(super) fn register_function(&mut self, entry: RegisteredFunction<'_>) {
        self.by_lang_and_name
            .entry((entry.language.to_owned(), entry.simple_name.to_owned()))
            .or_default()
            .push(entry.function_index);
        for alias in entry.export_aliases {
            if alias != entry.simple_name {
                self.by_lang_and_name
                    .entry((entry.language.to_owned(), alias.clone()))
                    .or_default()
                    .push(entry.function_index);
            }
        }
        self.by_lang_module_and_name
            .entry((
                entry.language.to_owned(),
                entry.module.to_owned(),
                entry.simple_name.to_owned(),
            ))
            .or_default()
            .push(entry.function_index);
        if entry.is_default {
            self.by_lang_and_default
                .entry(entry.language.to_owned())
                .or_default()
                .push(entry.function_index);
        }
    }

    pub(super) fn register_method(
        &mut self,
        language: &str,
        module: &str,
        class_name: &str,
        method_name: &str,
        function_index: usize,
    ) {
        self.by_lang_module_class_and_name
            .entry((
                language.to_owned(),
                module.to_owned(),
                class_name.to_owned(),
                method_name.to_owned(),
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

    pub(super) fn defaults(&self, language: &str) -> &[usize] {
        self.by_lang_and_default
            .get(language)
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

    pub(super) fn by_class_method(
        &self,
        language: &str,
        module: &str,
        class_name: &str,
        method_name: &str,
    ) -> &[usize] {
        self.by_lang_module_class_and_name
            .get(&(
                language.to_owned(),
                module.to_owned(),
                class_name.to_owned(),
                method_name.to_owned(),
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

pub(super) struct FunctionIndexer<'a, 'b> {
    root: &'a Path,
    file_index: usize,
    file: &'a ParsedSourceFile,
    target: &'b mut IndexTarget<'a>,
    symbol_counts: BTreeMap<String, usize>,
    exports: FileExportInfo,
}

impl<'a, 'b> FunctionIndexer<'a, 'b> {
    pub(super) fn new(
        root: &'a Path,
        file_index: usize,
        file: &'a ParsedSourceFile,
        target: &'b mut IndexTarget<'a>,
    ) -> Self {
        let exports = if file.family == LanguageFamily::JavaScriptTypeScript {
            collect_js_exports(file.tree.root_node(), file)
        } else {
            FileExportInfo::default()
        };
        Self {
            root,
            file_index,
            file,
            target,
            symbol_counts: BTreeMap::new(),
            exports,
        }
    }

    pub(super) fn index(&mut self, node: Node<'_>) {
        self.index_with_context(node, None, None);
    }

    fn index_with_context(
        &mut self,
        node: Node<'_>,
        owner: Option<usize>,
        enclosing_class: Option<&str>,
    ) {
        if let Some(class_name) = class_declaration_name(node, self.file) {
            if let Some(body) = node.child_by_field_name("body") {
                self.index_children(body, owner, Some(&class_name));
            }
            return;
        }
        if let Some(parts) = function_parts(node, self.file, enclosing_class) {
            let body = parts.body;
            let function_index = self.record_function(node, parts, owner, enclosing_class);
            self.index_children(body, Some(function_index), enclosing_class);
            return;
        }
        self.index_children(node, owner, enclosing_class);
    }

    fn record_function(
        &mut self,
        node: Node<'_>,
        parts: FunctionParts<'_>,
        owner: Option<usize>,
        enclosing_class: Option<&str>,
    ) -> usize {
        let module = stable_path(self.root, &self.file.file.path);
        let lang = language(self.file);
        let qualified_name = self.qualified_name(&parts, owner);
        let symbol = format!("{lang}:{module}::{qualified_name}");
        let id_prefix = self.unique_id_prefix(&symbol);
        let (record, default_export) =
            self.build_function_record(node, &parts, (&module, &symbol, &id_prefix), owner);
        let function_index = self.target.graph.functions.len();
        self.target.graph.functions.push(record);
        self.register_in_lookup(
            LookupRegistration {
                lang,
                module: &module,
                owner,
                default_export,
                function_index,
            },
            &parts,
        );
        self.target.indexed.push(IndexedFunction {
            file_index: self.file_index,
            function_index,
            id_prefix,
            enclosing_class: parts
                .class_name
                .or_else(|| enclosing_class.map(str::to_owned)),
            node_start: node.start_byte(),
            node_end: node.end_byte(),
            node_kind: node.kind().to_owned(),
            body_start: parts.body.start_byte(),
            body_end: parts.body.end_byte(),
            body_kind: parts.body.kind().to_owned(),
        });
        function_index
    }

    fn build_function_record(
        &mut self,
        node: Node<'_>,
        parts: &FunctionParts<'_>,
        names: (&str, &str, &str),
        owner: Option<usize>,
    ) -> (FunctionRecord, bool) {
        let (module, symbol, id_prefix) = names;
        let lang = language(self.file);
        let identity = ParameterIdentity {
            module,
            symbol,
            id_prefix,
        };
        let params = index_parameters(self.file, parts.parameters, &identity, self.target.graph);
        let return_node = add_location(
            self.target.graph,
            FlowLocation {
                id: format!("flow:{lang}:{module}:{id_prefix}:return"),
                kind: FlowNodeKind::Return,
                language: lang.into(),
                path: self.file.file.display_path.clone(),
                line: node.start_position().row + 1,
                function: symbol.into(),
                module: module.into(),
                name: "return".into(),
            },
        );
        let is_top_level = owner.is_none() && parts.class_name.is_none();
        let public = if is_top_level {
            parts.public
                || self.exports.exported_names.contains(&parts.name)
                || self.exports.default_names.contains(&parts.name)
        } else {
            parts.public
        };
        let default_export = is_top_level
            && (parts.default_export || self.exports.default_names.contains(&parts.name));
        (
            FunctionRecord {
                symbol: symbol.into(),
                public,
                default_export,
                owner,
                crate_key: lang.into(),
                module: module.into(),
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
                parameter_nodes: params.nodes,
                parameter_groups: params.groups,
                parameter_groups_exact: params.groups_exact,
                min_arity: params.min_arity,
                variadic: params.variadic,
                return_node,
            },
            default_export,
        )
    }

    fn qualified_name(&self, parts: &FunctionParts<'_>, owner: Option<usize>) -> String {
        match (owner, parts.class_name.as_deref()) {
            (Some(owner_idx), _) => format!(
                "{}::{}",
                self.target.graph.functions[owner_idx]
                    .symbol
                    .split_once("::")
                    .map(|(_, name)| name)
                    .unwrap_or(&self.target.graph.functions[owner_idx].symbol),
                parts.name
            ),
            (None, Some(class_name)) => format!("{class_name}::{}", parts.name),
            (None, None) => parts.name.clone(),
        }
    }

    fn unique_id_prefix(&mut self, symbol: &str) -> String {
        let occurrence = self.symbol_counts.entry(symbol.to_owned()).or_insert(0);
        let id_prefix = if *occurrence == 0 {
            symbol.to_owned()
        } else {
            format!("{symbol}#{}", *occurrence)
        };
        *occurrence += 1;
        id_prefix
    }

    fn register_in_lookup(&mut self, reg: LookupRegistration<'_>, parts: &FunctionParts<'_>) {
        if let Some(class_name) = &parts.class_name
            && reg.owner.is_none()
        {
            self.target.lookup.register_method(
                reg.lang,
                reg.module,
                class_name,
                &parts.name,
                reg.function_index,
            );
        } else {
            let aliases = self
                .exports
                .export_aliases
                .get(&parts.name)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            self.target.lookup.register_function(RegisteredFunction {
                language: reg.lang,
                module: reg.module,
                simple_name: &parts.name,
                export_aliases: aliases,
                is_default: reg.default_export,
                function_index: reg.function_index,
            });
        }
    }

    fn index_children(
        &mut self,
        node: Node<'_>,
        owner: Option<usize>,
        enclosing_class: Option<&str>,
    ) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.index_with_context(child, owner, enclosing_class);
        }
    }
}

fn class_declaration_name(node: Node<'_>, file: &ParsedSourceFile) -> Option<String> {
    match file.family {
        LanguageFamily::JavaScriptTypeScript
            if matches!(
                node.kind(),
                "class_declaration" | "abstract_class_declaration" | "class"
            ) =>
        {
            node.child_by_field_name("name")
                .and_then(|name| node_text(name, file))
        }
        LanguageFamily::Python if node.kind() == "class_definition" => node
            .child_by_field_name("name")
            .and_then(|name| node_text(name, file)),
        _ => None,
    }
}

struct LookupRegistration<'a> {
    lang: &'a str,
    module: &'a str,
    owner: Option<usize>,
    default_export: bool,
    function_index: usize,
}

struct FunctionParts<'tree> {
    name: String,
    parameters: Node<'tree>,
    body: Node<'tree>,
    public: bool,
    default_export: bool,
    class_name: Option<String>,
}

fn function_parts<'tree>(
    node: Node<'tree>,
    file: &ParsedSourceFile,
    enclosing_class: Option<&str>,
) -> Option<FunctionParts<'tree>> {
    match file.family {
        LanguageFamily::JavaScriptTypeScript => js_function_parts(node, file, enclosing_class),
        LanguageFamily::Python if node.kind() == "function_definition" => {
            let name = node_text(node.child_by_field_name("name")?, file)?;
            Some(FunctionParts {
                public: !name.starts_with('_'),
                default_export: false,
                name,
                parameters: node.child_by_field_name("parameters")?,
                body: node.child_by_field_name("body")?,
                class_name: enclosing_class.map(str::to_owned),
            })
        }
        _ => None,
    }
}

fn js_function_parts<'tree>(
    node: Node<'tree>,
    file: &ParsedSourceFile,
    enclosing_class: Option<&str>,
) -> Option<FunctionParts<'tree>> {
    match node.kind() {
        "function_declaration" | "generator_function_declaration" => {
            let name = node_text(node.child_by_field_name("name")?, file)?;
            let (public, default_export) = export_flags(node, file);
            Some(FunctionParts {
                public,
                default_export,
                name,
                parameters: node.child_by_field_name("parameters")?,
                body: node.child_by_field_name("body")?,
                class_name: None,
            })
        }
        "variable_declarator" => js_variable_function_parts(node, file),
        "method_definition" | "public_field_definition" | "field_definition" => {
            js_method_parts(node, file, enclosing_class)
        }
        "export_statement" => js_default_export_fn_parts(node, file),
        _ => None,
    }
}

fn js_variable_function_parts<'tree>(
    node: Node<'tree>,
    file: &ParsedSourceFile,
) -> Option<FunctionParts<'tree>> {
    let value = node.child_by_field_name("value")?;
    if !matches!(
        value.kind(),
        "arrow_function" | "function_expression" | "generator_function"
    ) {
        return None;
    }
    let (public, default_export) = export_flags(node, file);
    let parameters = value
        .child_by_field_name("parameters")
        .or_else(|| value.child_by_field_name("parameter"))?;
    Some(FunctionParts {
        public,
        default_export,
        name: node_text(node.child_by_field_name("name")?, file)?,
        parameters,
        body: value.child_by_field_name("body")?,
        class_name: None,
    })
}

fn js_method_parts<'tree>(
    node: Node<'tree>,
    file: &ParsedSourceFile,
    enclosing_class: Option<&str>,
) -> Option<FunctionParts<'tree>> {
    let name = node_text(node.child_by_field_name("name")?, file)?;
    let (parameters, body) = if node.kind() == "method_definition" {
        (
            node.child_by_field_name("parameters")?,
            node.child_by_field_name("body")?,
        )
    } else {
        let value = node.child_by_field_name("value")?;
        if !matches!(
            value.kind(),
            "arrow_function" | "function_expression" | "generator_function"
        ) {
            return None;
        }
        (
            value
                .child_by_field_name("parameters")
                .or_else(|| value.child_by_field_name("parameter"))?,
            value.child_by_field_name("body")?,
        )
    };
    Some(FunctionParts {
        public: !name.starts_with('#') && !has_private_modifier(node, file),
        default_export: false,
        name,
        parameters,
        body,
        class_name: enclosing_class.map(str::to_owned),
    })
}

fn js_default_export_fn_parts<'tree>(
    node: Node<'tree>,
    file: &ParsedSourceFile,
) -> Option<FunctionParts<'tree>> {
    if !has_default_export_keyword(node, file) {
        return None;
    }
    let value = node.child_by_field_name("value")?;
    if !matches!(
        value.kind(),
        "arrow_function" | "function_expression" | "generator_function"
    ) {
        return None;
    }
    let name = value
        .child_by_field_name("name")
        .and_then(|n| node_text(n, file))
        .unwrap_or_else(|| "default".into());
    let parameters = value
        .child_by_field_name("parameters")
        .or_else(|| value.child_by_field_name("parameter"))?;
    Some(FunctionParts {
        public: true,
        default_export: true,
        name,
        parameters,
        body: value.child_by_field_name("body")?,
        class_name: None,
    })
}

fn has_private_modifier(node: Node<'_>, file: &ParsedSourceFile) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).any(|child| {
        child.kind() == "accessibility_modifier"
            && node_text(child, file).as_deref() == Some("private")
    })
}
