use crate::evidence_analysis::DetectedEvidenceInput;
use crate::index::SourceFile;
use crate::model::{DetectedEvidence, DetectedMeasurement, DetectedSubject, MetricId, Rule};

use super::{FunctionMetric, StructureOptions, TypeMetric};

pub(super) fn scan_function_metrics<'a>(
    file: &SourceFile,
    functions: impl Iterator<Item = &'a FunctionMetric>,
    options: &StructureOptions,
    wanted: &impl Fn(Rule) -> bool,
    detections: &mut Vec<DetectedEvidence>,
) {
    let want_long = wanted(Rule::LongFunction);
    let want_complex = wanted(Rule::ComplexFunction);
    let want_nesting = wanted(Rule::DeepNesting);
    if !want_long && !want_complex && !want_nesting {
        return;
    }

    let mut emit = |function: &FunctionMetric,
                    rule: Rule,
                    message: String,
                    measurement: DetectedMeasurement| {
        detections.push(DetectedEvidence::from(DetectedEvidenceInput::with_subject(
            rule,
            DetectedSubject::symbol(
                "function",
                function.name.clone(),
                Some(format!("arity:{}", function.parameter_count)),
            ),
            file.display_path.clone(),
            Some(function.line),
            message,
            vec![measurement],
        )));
    };

    for function in functions {
        if want_long && function.lines > options.max_function_lines {
            emit(
                function,
                Rule::LongFunction,
                format!(
                    "function `{}` spans {} lines; consider extracting smaller steps",
                    function.name, function.lines
                ),
                DetectedMeasurement::threshold(
                    MetricId::FunctionLoc,
                    function.lines,
                    options.max_function_lines,
                    "lines",
                ),
            );
        }
        if want_complex && function.complexity > options.max_function_complexity {
            emit(
                function,
                Rule::ComplexFunction,
                format!(
                    "function `{}` has estimated complexity {}; consider reducing branches",
                    function.name, function.complexity
                ),
                DetectedMeasurement::threshold(
                    MetricId::FunctionComplexity,
                    function.complexity,
                    options.max_function_complexity,
                    "complexity",
                ),
            );
        }
        if want_nesting && function.nesting_depth > options.max_nesting_depth {
            emit(
                function,
                Rule::DeepNesting,
                format!(
                    "function `{}` nests control flow {} levels deep",
                    function.name, function.nesting_depth
                ),
                DetectedMeasurement::threshold(
                    MetricId::FunctionNestingDepth,
                    function.nesting_depth,
                    options.max_nesting_depth,
                    "levels",
                ),
            );
        }
    }
}

pub(super) fn scan_type_metrics<'a>(
    file: &SourceFile,
    types: impl Iterator<Item = &'a TypeMetric>,
    options: &StructureOptions,
    detections: &mut Vec<DetectedEvidence>,
) {
    for type_metric in types {
        if type_metric.lines > options.max_type_lines
            || type_metric.members > options.max_type_members
        {
            detections.push(DetectedEvidence::from(DetectedEvidenceInput::with_subject(
                Rule::LargeType,
                DetectedSubject::symbol("type", type_metric.name.clone(), None),
                file.display_path.clone(),
                Some(type_metric.line),
                format!(
                    "type `{}` spans {} lines and has {} members; consider splitting responsibilities",
                    type_metric.name, type_metric.lines, type_metric.members
                ),
                vec![
                    DetectedMeasurement::threshold(
                        MetricId::TypeLoc,
                        type_metric.lines,
                        options.max_type_lines,
                        "lines",
                    ),
                    DetectedMeasurement::threshold(
                        MetricId::TypeMemberCount,
                        type_metric.members,
                        options.max_type_members,
                        "members",
                    ),
                ],
            )));
        }
    }
}
