use super::*;

pub(super) struct ParameterIdentity<'a> {
    pub module: &'a str,
    pub symbol: &'a str,
    pub id_prefix: &'a str,
}

#[derive(Default)]
pub(super) struct IndexedDynamicParams {
    pub nodes: Vec<NodeId>,
    pub groups: Vec<Vec<NodeId>>,
    pub groups_exact: Vec<bool>,
    pub min_arity: usize,
    pub variadic: bool,
}

struct ParameterSlot {
    bindings: Vec<(String, usize)>,
    is_exact: bool,
    is_optional: bool,
    is_variadic: bool,
}

impl IndexedDynamicParams {
    fn push_slot(
        &mut self,
        graph: &mut FlowGraph,
        file: &ParsedSourceFile,
        identity: &ParameterIdentity<'_>,
        slot: ParameterSlot,
    ) {
        let mut group = Vec::with_capacity(slot.bindings.len());
        for (name, line) in slot.bindings {
            let ordinal = self.nodes.len();
            let param_node = add_param_node(
                graph,
                file,
                identity,
                ParamBinding {
                    ordinal,
                    name,
                    line,
                },
            );
            self.nodes.push(param_node);
            group.push(param_node);
        }
        if slot.is_variadic {
            self.variadic = true;
        }
        if !slot.is_optional && !slot.is_variadic {
            self.min_arity += 1;
        }
        self.groups.push(group);
        self.groups_exact.push(slot.is_exact);
    }
}

pub(super) fn index_parameters(
    file: &ParsedSourceFile,
    parameters: Node<'_>,
    identity: &ParameterIdentity<'_>,
    graph: &mut FlowGraph,
) -> IndexedDynamicParams {
    let mut output = IndexedDynamicParams::default();

    if parameters.kind() == NODE_IDENTIFIER {
        if let Some(name) = node_text(parameters, file) {
            output.push_slot(
                graph,
                file,
                identity,
                ParameterSlot {
                    bindings: vec![(name, parameters.start_position().row + 1)],
                    is_exact: true,
                    is_optional: false,
                    is_variadic: false,
                },
            );
        }
        return output;
    }

    let mut cursor = parameters.walk();
    for param in parameters.named_children(&mut cursor) {
        if matches!(
            param.kind(),
            "comment" | "positional_separator" | "keyword_separator"
        ) {
            continue;
        }
        let Some((pattern, is_optional, is_variadic)) = unpack_parameter_slot(param, file) else {
            continue;
        };
        let mut bindings = Vec::new();
        collect_pattern_bindings(pattern, file, &mut bindings);
        if file.family == LanguageFamily::JavaScriptTypeScript
            && bindings.len() == 1
            && bindings[0].0 == "this"
        {
            continue;
        }
        let is_exact = bindings.len() == 1 && pattern.kind() == NODE_IDENTIFIER;
        output.push_slot(
            graph,
            file,
            identity,
            ParameterSlot {
                bindings,
                is_exact,
                is_optional,
                is_variadic,
            },
        );
    }
    output
}

struct ParamBinding {
    ordinal: usize,
    name: String,
    line: usize,
}

fn add_param_node(
    graph: &mut FlowGraph,
    file: &ParsedSourceFile,
    identity: &ParameterIdentity<'_>,
    binding: ParamBinding,
) -> NodeId {
    add_location(
        graph,
        FlowLocation {
            id: format!(
                "flow:{}:{}:{}:param-{}",
                language(file),
                identity.module,
                identity.id_prefix,
                binding.ordinal
            ),
            kind: FlowNodeKind::Parameter,
            language: language(file).into(),
            path: file.file.display_path.clone(),
            line: binding.line,
            function: identity.symbol.into(),
            module: identity.module.into(),
            name: binding.name,
        },
    )
}

fn unpack_parameter_slot<'tree>(
    param: Node<'tree>,
    file: &ParsedSourceFile,
) -> Option<(Node<'tree>, bool, bool)> {
    match file.family {
        LanguageFamily::JavaScriptTypeScript => unpack_js_parameter(param),
        LanguageFamily::Python => unpack_python_parameter(param),
        _ => None,
    }
}

fn unpack_js_parameter(param: Node<'_>) -> Option<(Node<'_>, bool, bool)> {
    match param.kind() {
        "required_parameter" => {
            let pattern = param
                .child_by_field_name("pattern")
                .or_else(|| first_pattern_child(param))?;
            let has_default = param.child_by_field_name("value").is_some();
            let is_variadic = pattern.kind() == "rest_pattern";
            Some((pattern, has_default || is_variadic, is_variadic))
        }
        "optional_parameter" => {
            let pattern = param
                .child_by_field_name("pattern")
                .or_else(|| first_pattern_child(param))?;
            Some((pattern, true, false))
        }
        "assignment_pattern" => Some((param.child_by_field_name("left")?, true, false)),
        "rest_pattern" => Some((param, true, true)),
        NODE_IDENTIFIER | "object_pattern" | "array_pattern" => Some((param, false, false)),
        _ => None,
    }
}

fn unpack_python_parameter(param: Node<'_>) -> Option<(Node<'_>, bool, bool)> {
    match param.kind() {
        NODE_IDENTIFIER | "tuple_pattern" | "list_pattern" => Some((param, false, false)),
        "default_parameter" | "typed_default_parameter" => {
            Some((param.child_by_field_name("name")?, true, false))
        }
        "typed_parameter" => {
            let inner = first_python_typed_pattern(param)?;
            let is_variadic = matches!(
                inner.kind(),
                "list_splat_pattern" | "dictionary_splat_pattern"
            );
            Some((inner, is_variadic, is_variadic))
        }
        "list_splat_pattern" | "dictionary_splat_pattern" => Some((param, true, true)),
        _ => None,
    }
}

fn first_pattern_child(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).find(|child| {
        !matches!(
            child.kind(),
            "decorator"
                | "accessibility_modifier"
                | "override_modifier"
                | "readonly"
                | "type_annotation"
        )
    })
}

fn first_python_typed_pattern(node: Node<'_>) -> Option<Node<'_>> {
    let type_id = node.child_by_field_name("type").map(|t| t.id());
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| Some(child.id()) != type_id)
}

fn collect_pattern_bindings(
    node: Node<'_>,
    file: &ParsedSourceFile,
    output: &mut Vec<(String, usize)>,
) {
    match node.kind() {
        NODE_IDENTIFIER | "shorthand_property_identifier_pattern" => {
            if let Some(name) = node_text(node, file) {
                output.push((name, node.start_position().row + 1));
            }
        }
        "assignment_pattern" | "object_assignment_pattern" => {
            if let Some(left) = node.child_by_field_name("left") {
                collect_pattern_bindings(left, file, output);
            }
        }
        "pair_pattern" => {
            if let Some(value) = node.child_by_field_name("value") {
                collect_pattern_bindings(value, file, output);
            }
        }
        "rest_pattern"
        | "object_pattern"
        | "array_pattern"
        | "tuple_pattern"
        | "list_pattern"
        | "list_splat_pattern"
        | "dictionary_splat_pattern" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_pattern_bindings(child, file, output);
            }
        }
        "type_annotation" | "type" | "comment" | "string" => {}
        _ => {}
    }
}
