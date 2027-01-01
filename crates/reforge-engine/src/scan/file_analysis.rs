use std::path::Path;

use anyhow::Result;

use crate::detectors::structure::collect_file_outline;
use crate::index::{
    ParsedSourceFile, SourceFile, is_test_path, parse_source_file_preserving_partial,
};
use crate::lang::language_name_for_path;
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
    pub(super) partial_parsed: Option<ParsedSourceFile>,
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

pub(super) fn analyze_loaded_source_file(
    source_file: SourceFile,
    execution: ExecutionPlan,
) -> Result<ScannedFileOutcome> {
    let is_test = is_test_path(Path::new(&source_file.display_path));

    let (parsed, partial_parsed, parse_failure) = if execution.should_parse_path(&source_file.path)
    {
        let language = language_name_for_path(&source_file.path);
        let outcome = parse_source_file_preserving_partial(source_file.clone())?;
        match (outcome.parsed, outcome.has_syntax_error) {
            (Some(clean), false) => (Some(clean), None, None),
            (partial, _) => {
                let failure = language.map(|lang| ParseFailure {
                    path: source_file.display_path.clone(),
                    language: lang.to_owned(),
                    reason: ParseFailureReason::SyntaxError,
                });
                (None, partial, failure)
            }
        }
    } else {
        (None, None, None)
    };

    let file_metric = FileRawMetric {
        path: source_file.display_path.clone(),
        loc: source_file.source.lines().count(),
        imports: 0,
        public_items: 0,
        is_test,
    };

    // When `collect_raw_metrics` is enabled or the `structure` stage will run,
    // the structure stage collects function/type metrics in the same single AST walk
    // so we skip the separate outline walk here.
    let deferred_to_structure =
        execution.collect_raw_metrics || execution.wants_any(crate::detectors::structure::RULES);
    let (functions, types) = if deferred_to_structure {
        (Vec::new(), Vec::new())
    } else {
        parsed.as_ref().map_or_else(
            || (Vec::new(), Vec::new()),
            |parsed| collect_file_outline(parsed, is_test, execution.codebase),
        )
    };

    Ok(ScannedFileOutcome::Analyzed(Box::new(
        AnalyzedFileOutcome {
            file_metric,
            functions,
            types,
            source_file,
            parsed,
            partial_parsed,
            parse_failure,
        },
    )))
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
        selected[Rule::DependencyCycle as usize] = true;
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
        let outcome = analyze_loaded_source_file(source.clone(), plan).unwrap();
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

        // When a structure rule is selected, outline collection is deferred to the structure stage.
        let mut structure_selected = [false; Rule::ALL.len()];
        structure_selected[Rule::LongFunction as usize] = true;
        let deferred = analyze_loaded_source_file(
            source,
            ExecutionPlan {
                codebase: true,
                collect_raw_metrics: false,
                selected_rules: structure_selected,
            },
        )
        .unwrap();
        let ScannedFileOutcome::Analyzed(deferred) = deferred else {
            panic!("expected analyzed outcome");
        };
        assert!(deferred.parsed.is_some());
        assert!(deferred.functions.is_empty() && deferred.types.is_empty());
    }
}
