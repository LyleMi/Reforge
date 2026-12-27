use std::collections::{BTreeMap, HashMap};

#[cfg(test)]
use anyhow::Result;

#[cfg(test)]
use crate::detectors::similarity::{SourceFile, parse_source_files};
use crate::detectors::similarity::ParsedSourceFile;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::lang::LanguageFamily;
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, Rule};
use crate::scan::asmdef::is_test_source;

mod extract;
use extract::{
    FunctionDefinition, IdentifierReference, UnusedFunctionContext, collect_unused_function_inputs,
};

#[derive(Debug, Clone)]
pub struct UnusedFunctionOptions {
    pub include_tests: bool,
}

#[cfg(test)]
pub fn scan_unused_functions(
    files: &[SourceFile],
    options: &UnusedFunctionOptions,
) -> Result<Vec<DetectedEvidence>> {
    let parsed_files = parse_source_files(files)?;
    Ok(scan_parsed_unused_functions(&parsed_files, options))
}

pub(crate) fn scan_parsed_unused_functions(
    files: &[ParsedSourceFile],
    options: &UnusedFunctionOptions,
) -> Vec<DetectedEvidence> {
    let mut definitions = Vec::new();
    let mut references = BTreeMap::<LanguageFamily, HashMap<String, Vec<IdentifierReference>>>::new();

    for (file_index, file) in files.iter().enumerate() {
        let context = UnusedFunctionContext {
            source: &file.file.source,
            file_index,
            family: file.family,
            collect_candidates: options.include_tests || !is_test_source(&file.file.path),
        };
        collect_unused_function_inputs(
            file.tree.root_node(),
            context,
            &mut definitions,
            &mut references,
        );
    }

    definitions
        .into_iter()
        .filter(|definition| !has_external_reference(definition, &references))
        .map(|definition| {
            let path = files[definition.file_index].file.display_path.clone();
            unused_function_detection(definition, path)
        })
        .collect()
}

fn has_external_reference(
    definition: &FunctionDefinition,
    references: &BTreeMap<LanguageFamily, HashMap<String, Vec<IdentifierReference>>>,
) -> bool {
    references
        .get(&definition.family)
        .and_then(|by_name| by_name.get(&definition.name))
        .is_some_and(|references| {
            references.iter().any(|reference| {
                reference.file_index != definition.file_index
                    || reference.byte < definition.start_byte
                    || reference.byte >= definition.end_byte
            })
        })
}

fn unused_function_detection(definition: FunctionDefinition, path: String) -> DetectedEvidence {
    let symbol = definition.name.clone();
    DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::UnusedFunction,
            path,
            Some(definition.line),
            format!(
                "function `{}` has no references outside its own body",
                definition.name
            ),
            vec![DetectedMeasurement::threshold(
                MetricId::FunctionReferences,
                0,
                1,
                "references",
            )],
        )
        .with_symbol_subject("function", symbol, None),
    )
}

#[cfg(test)]
#[path = "../unused_functions_tests.rs"]
mod tests;
