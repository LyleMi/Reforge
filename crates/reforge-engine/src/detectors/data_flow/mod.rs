mod compose;
mod coverage;
mod dynamic;
mod model;
mod observe;
mod policy;
mod rust;

const NODE_IDENTIFIER: &str = "identifier";

use std::path::Path;

use anyhow::Result;

use crate::detectors::similarity::ParsedSourceFile;
use crate::lang::LanguageFamily;
use crate::model::{DetectedEvidence, FlowAnalysisSummary, ParseFailure};
use crate::scan::config::DataFlowConfig;

#[derive(Debug, Default)]
pub(crate) struct DataFlowScan {
    pub detections: Vec<DetectedEvidence>,
    pub summary: FlowAnalysisSummary,
}

#[cfg(test)]
pub(crate) fn scan_data_flow(
    root: &Path,
    files: &[ParsedSourceFile],
    parse_failures: &[ParseFailure],
    config: &DataFlowConfig,
) -> Result<DataFlowScan> {
    scan_data_flow_with_ir(root, files, parse_failures, config, false)
}

pub(super) fn is_test_path(root: &Path, path: &Path) -> bool {
    let root_norm = crate::pathing::normalize_path_text(&root.to_string_lossy());
    let path_norm = crate::pathing::normalize_path_text(&path.to_string_lossy());
    let root_trimmed = root_norm.trim_end_matches('/');
    let relative = if !root_trimmed.is_empty() && root_trimmed != "." {
        path_norm
            .strip_prefix(&format!("{root_trimmed}/"))
            .unwrap_or(&path_norm)
    } else {
        path_norm.as_str()
    };
    crate::index::is_test_path(Path::new(relative))
}

pub(crate) fn scan_data_flow_with_ir(
    root: &Path,
    files: &[ParsedSourceFile],
    _parse_failures: &[ParseFailure],
    config: &DataFlowConfig,
    materialize_flow_ir: bool,
) -> Result<DataFlowScan> {
    let mut graph = rust::build_graph(root, files);
    dynamic::extend_graph(
        root,
        files,
        &mut graph,
        LanguageFamily::JavaScriptTypeScript,
    );
    dynamic::extend_graph(root, files, &mut graph, LanguageFamily::Python);
    graph.finish();
    let observe_result = observe::evaluate(root, &graph, config);
    let policy_result = if !config.boundaries.is_empty() {
        policy::evaluate_policies(
            root,
            &mut graph,
            &config.boundaries,
            config.max_function_hops,
            config.work_budget,
        )?
    } else {
        policy::PolicyResult {
            detections: Vec::new(),
            truncated_paths: 0,
            protected_sources: 0,
        }
    };
    let mut detections = observe_result.detections;
    detections.extend(policy_result.detections);
    detections.sort_by(|left, right| left.semantic_anchor.cmp(&right.semantic_anchor));
    let mut summary = coverage::coverage_summary(
        &graph,
        policy_result.truncated_paths + observe_result.truncated_paths,
    );
    summary.policy_configured = !config.boundaries.is_empty();
    summary.protected_sources_evaluated = policy_result.protected_sources;
    summary.relay_sources_evaluated = observe_result.evaluated_sources;
    if materialize_flow_ir {
        summary.program = Some(model::program_snapshot(&graph));
    }
    Ok(DataFlowScan {
        detections,
        summary,
    })
}

#[cfg(test)]
mod tests;
