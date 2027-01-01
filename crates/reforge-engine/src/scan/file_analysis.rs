use std::path::Path;

use anyhow::Result;
use tree_sitter::Node;

use crate::index::{ParsedSourceFile, SourceFile, is_test_path, parse_source_file};
use crate::lang::{LanguageSpec, language_name_for_path, spec_for_path};
use crate::model::{
    FileRawMetric, FunctionRawMetric, ParseFailure, ParseFailureReason, SourceFailure,
    TypeRawMetric,
};

use super::ExecutionPlan;

pub(super) struct AnalyzedFileOutcome {
    pub(super) file_metric: FileRawMetric,
    pub(super) functions: Vec<FunctionRawMetric>,
    pub(super) types: Vec<TypeRawMetric>,
    pub(super) source_file: SourceFile,
    pub(super) parsed: Option<ParsedSourceFile>,
    pub(super) parse_failure: Option<ParseFailure>,
}

pub(super) enum ScannedFileOutcome {
    Skipped,
    SourceFailure(SourceFailure),
    Analyzed(Box<AnalyzedFileOutcome>),
}

pub(super) fn is_supported_source(path: &Path) -> bool {
    language_name_for_path(path).is_some()
}

pub(super) fn is_parseable_source(path: &Path) -> bool {
    spec_for_path(path).is_some()
}

pub(super) fn analyze_loaded_source_file(
    source_file: SourceFile,
    execution: ExecutionPlan,
) -> Result<ScannedFileOutcome> {
    let is_test = is_test_path(Path::new(&source_file.display_path));

    let (parsed, parse_failure) = if execution.should_parse_path(&source_file.path) {
        let parsed = parse_source_file(source_file.clone())?;
        let failure = (parsed.is_none() && spec_for_path(&source_file.path).is_some()).then(|| {
            ParseFailure {
                path: source_file.display_path.clone(),
                language: language_name_for_path(&source_file.path)
                    .unwrap_or("unknown")
                    .to_owned(),
                reason: ParseFailureReason::SyntaxError,
            }
        });
        (parsed, failure)
    } else {
        (None, None)
    };

    let file_metric = FileRawMetric {
        path: source_file.display_path.clone(),
        loc: source_file.source.lines().count(),
        imports: 0,
        public_items: 0,
        is_test,
    };

    // Always extract function/type outline identically regardless of `--metrics-output`.
    let (functions, types) = parsed.as_ref().map_or_else(
        || (Vec::new(), Vec::new()),
        |parsed| extract_lightweight_outline(parsed, is_test, execution.codebase),
    );

    Ok(ScannedFileOutcome::Analyzed(Box::new(
        AnalyzedFileOutcome {
            file_metric,
            functions,
            types,
            source_file,
            parsed,
            parse_failure,
        },
    )))
}

fn extract_lightweight_outline(
    parsed: &ParsedSourceFile,
    is_test: bool,
    include_types: bool,
) -> (Vec<FunctionRawMetric>, Vec<TypeRawMetric>) {
    let mut collector = OutlineCollector {
        spec: parsed.family.spec(),
        path: &parsed.file.display_path,
        source: &parsed.file.source,
        is_test,
        include_types,
        functions: Vec::new(),
        types: Vec::new(),
    };
    collector.visit(parsed.tree.root_node(), false);
    (collector.functions, collector.types)
}

struct OutlineCollector<'a> {
    spec: &'static LanguageSpec,
    path: &'a str,
    source: &'a str,
    is_test: bool,
    include_types: bool,
    functions: Vec<FunctionRawMetric>,
    types: Vec<TypeRawMetric>,
}

impl OutlineCollector<'_> {
    fn visit(&mut self, node: Node<'_>, in_inline_test: bool) {
        let in_inline_test = in_inline_test || self.spec.is_inline_test_item(node, self.source);
        let is_test = self.is_test || in_inline_test;
        if let Some(callable) = self.spec.extract_callable(node, self.source) {
            let start = node.start_position().row;
            let end = node.end_position().row;
            self.functions.push(FunctionRawMetric {
                path: self.path.to_string(),
                name: callable.name.unwrap_or_else(|| "<anonymous>".into()),
                line: start + 1,
                loc: end.saturating_sub(start) + 1,
                complexity: 0,
                nesting_depth: 0,
                parameter_count: 0,
                is_test,
            });
        }
        if self.include_types
            && let Some(name) = self.spec.extract_type_name(node, self.source)
        {
            let start = node.start_position().row;
            let end = node.end_position().row;
            self.types.push(TypeRawMetric {
                path: self.path.to_string(),
                name,
                line: start + 1,
                loc: end.saturating_sub(start) + 1,
                member_count: 0,
                is_test,
            });
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.visit(child, in_inline_test);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Rule;

    #[test]
    fn skips_ast_parsing_when_only_non_ast_rules_are_selected() {
        let mut selected = [false; Rule::ALL.len()];
        selected[Rule::LargeFile as usize] = true;
        let plan = ExecutionPlan {
            codebase: true,
            collect_raw_metrics: false,
            selected_rules: selected,
        };
        assert!(!plan.should_parse_path(Path::new("src/app.rs")));

        let source = SourceFile::new("src/big.rs", "// TODO: marker\nfn a() {}\nfn b() {}\n");
        let outcome = analyze_loaded_source_file(source, plan).unwrap();
        match outcome {
            ScannedFileOutcome::Analyzed(analyzed) => {
                assert!(analyzed.parsed.is_none());
                assert_eq!(analyzed.file_metric.path, "src/big.rs");
                assert_eq!(analyzed.file_metric.loc, 3);
            }
            _ => panic!("expected analyzed outcome"),
        }
    }

    #[test]
    fn tags_inline_rust_test_items_as_is_test_while_preserving_production_symbols() {
        let mut selected = [false; Rule::ALL.len()];
        selected[Rule::LongFunction as usize] = true;
        let plan = ExecutionPlan {
            codebase: true,
            collect_raw_metrics: false,
            selected_rules: selected,
        };
        let source = SourceFile::new(
            "src/lib.rs",
            r#"
pub struct ProdStruct {
    pub x: i32,
}

pub fn prod_fn() {}

#[test]
fn standalone_test() {}

#[cfg(test)]
mod tests {
    struct TestHelperStruct {
        y: i32,
    }

    fn helper_in_mod() {}

    #[test]
    fn test_in_mod() {}
}
"#,
        );
        let outcome = analyze_loaded_source_file(source, plan).unwrap();
        let ScannedFileOutcome::Analyzed(analyzed) = outcome else {
            panic!("expected analyzed outcome");
        };
        assert!(!analyzed.file_metric.is_test);

        let fn_flags: Vec<(&str, bool)> = analyzed
            .functions
            .iter()
            .map(|f| (f.name.as_str(), f.is_test))
            .collect();
        assert_eq!(
            fn_flags,
            vec![
                ("prod_fn", false),
                ("standalone_test", true),
                ("helper_in_mod", true),
                ("test_in_mod", true),
            ]
        );

        let type_flags: Vec<(&str, bool)> = analyzed
            .types
            .iter()
            .map(|t| (t.name.as_str(), t.is_test))
            .collect();
        assert_eq!(
            type_flags,
            vec![("ProdStruct", false), ("TestHelperStruct", true)]
        );
    }
}
