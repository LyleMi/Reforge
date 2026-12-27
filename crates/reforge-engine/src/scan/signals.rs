use crate::evidence_analysis::DetectedEvidenceInput;

use super::*;

mod parallel;
use parallel::{StageSelection, run_parallel_stages};

pub(super) struct ScanSignalContext<'a> {
    pub(super) root: &'a Path,
    pub(super) args: &'a EffectiveConfig,
    pub(super) data_flow: &'a config::DataFlowConfig,
    pub(super) architecture: &'a config::ArchitectureConfig,
    pub(super) plan: ExecutionPlan,
    pub(super) progress: &'a mut dyn ProgressSink,
    pub(super) scan: &'a mut WorkspaceIndex,
}

impl ScanSignalContext<'_> {
    pub(super) fn run(&mut self) -> Result<()> {
        let stages = StageSelection::from_plan(self.plan);
        let parallel_workers = std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1);

        if stages.count() >= 2 && parallel_workers > 1 {
            run_parallel_stages(self, stages)?;
        } else {
            run_serial_stages(self, stages)?;
        }

        // Run similarity after the parallel stage pool so its internal worker pool
        // never oversubscribes OS threads.
        if self.plan.wants(Rule::SimilarFunctions) {
            scan_similarity_signals(self)?;
        }

        Ok(())
    }
}

fn run_serial_stages(ctx: &mut ScanSignalContext<'_>, stages: StageSelection) -> Result<()> {
    if stages.structure {
        scan_structural_signals(ctx)?;
    }
    if stages.duplicate_files {
        ctx.scan
            .detections
            .extend(crate::detectors::duplicate_files::scan(
                &ctx.scan.codebase_sources,
                ctx.args.min_duplicate_file_lines,
            ));
    }
    if stages.comment_hygiene {
        ctx.scan
            .detections
            .extend(comment_hygiene_detections(&ctx.scan.parsed_sources));
    }
    if stages.unused {
        scan_unused_function_signals(ctx);
    }
    if stages.dep_graph {
        scan_dependency_graph_signals(ctx);
    }
    if stages.drift {
        scan_concept_drift_signals(ctx);
    }
    if stages.agent_signals {
        scan_agent_signals(ctx);
    }
    if stages.dataflow {
        scan_data_flow_signals(ctx)?;
    }
    Ok(())
}

fn scan_data_flow_signals(ctx: &mut ScanSignalContext<'_>) -> Result<()> {
    ctx.progress.report(&format!(
        "Analyzing exact and conservative Dataflow paths in {} parsed files",
        ctx.scan.parsed_sources.len()
    ));
    let mut flow = crate::detectors::data_flow::scan_data_flow_with_ir(
        ctx.root,
        &ctx.scan.parsed_sources,
        &ctx.scan.parse_failures,
        ctx.data_flow,
        ctx.plan.materialize_flow_ir,
    )?;
    ctx.scan.detections.append(&mut flow.detections);
    ctx.scan.flow_analysis = flow.summary;
    Ok(())
}

fn scan_dependency_graph_signals(ctx: &mut ScanSignalContext<'_>) {
    ctx.progress.report(&format!(
        "Analyzing dependency graph in {} files",
        ctx.scan.codebase_sources.len()
    ));
    let dependency_scan = scan_dependency_graph_report(&ctx.scan.codebase_sources, ctx.root);
    ctx.scan.unresolved_dependency_edges = dependency_scan.unresolved_edges;
    ctx.scan.unresolved_dependency_edges_by_file = dependency_scan.unresolved_by_file;
    ctx.scan.dependency_graph = dependency_scan.snapshot;
    ctx.scan.detections.extend(dependency_scan.detections);
}

fn scan_concept_drift_signals(ctx: &mut ScanSignalContext<'_>) {
    ctx.progress.report(&format!(
        "Analyzing concept drift signals in {} files",
        ctx.scan.codebase_sources.len()
    ));
    let options = build_drift_options(ctx.args);
    ctx.scan.detections.extend(scan_concept_drift_selected(
        &ctx.scan.codebase_sources,
        &options,
        |rule| ctx.plan.wants(rule),
    ));
}

fn scan_agent_signals(ctx: &mut ScanSignalContext<'_>) {
    ctx.progress.report(&format!(
        "Analyzing semantic and contract signals in {} files",
        ctx.scan.codebase_sources.len()
    ));
    let facts = crate::detectors::facts::extract_workspace_facts(
        ctx.root,
        &ctx.scan.parsed_sources,
        &ctx.scan.codebase_sources,
    );
    ctx.scan
        .detections
        .extend(crate::detectors::agent_signals::scan_agent_signals(
            ctx.root,
            &ctx.scan.codebase_sources,
            &facts,
            ctx.architecture,
            |rule| ctx.plan.wants(rule),
        ));
}

fn scan_structural_signals(ctx: &mut ScanSignalContext<'_>) -> Result<()> {
    ctx.progress.report(&format!(
        "Analyzing structural signals in {} files",
        ctx.scan.parsed_sources.len()
    ));
    let structure_options = build_structure_options(ctx.args);
    ctx.scan
        .detections
        .extend(crate::detectors::structure::scan_parsed_structure(
            &ctx.scan.parsed_sources,
            &structure_options,
        )?);
    Ok(())
}

fn scan_unused_function_signals(ctx: &mut ScanSignalContext<'_>) {
    ctx.progress.report(&format!(
        "Analyzing unused functions in {} files",
        ctx.scan.parsed_sources.len()
    ));
    let options = UnusedFunctionOptions {
        include_tests: false,
    };
    ctx.scan.detections.extend(scan_parsed_unused_functions(
        &ctx.scan.parsed_sources,
        &options,
    ));
}

fn scan_similarity_signals(ctx: &mut ScanSignalContext<'_>) -> Result<usize> {
    ctx.progress.report(&format!(
        "Analyzing similar functions in {} files",
        ctx.scan.parsed_sources.len()
    ));
    let similarity_options = SimilarFunctionOptions {
        min_group_size: ctx.args.min_similar_functions,
        min_tokens: ctx.args.min_function_tokens,
        threshold: ctx.args.function_similarity,
        include_test_similarity: false,
    };
    let mut similarity_progress = ScanSimilarityProgress {
        progress: ctx.progress,
    };
    let similarity_scan = scan_parsed_similar_functions_report_with_progress(
        &ctx.scan.parsed_sources,
        &similarity_options,
        &mut similarity_progress,
    )?;
    ctx.scan.stats.function_candidates = similarity_scan.candidate_count;
    ctx.scan.similarity_comparisons = similarity_scan.comparison_stats;
    ctx.scan.detections.extend(similarity_scan.detections);
    Ok(ctx
        .scan
        .detections
        .iter()
        .filter(|detection| detection.kind == Rule::SimilarFunctions)
        .count())
}

pub(self) fn build_structure_options(args: &EffectiveConfig) -> StructureOptions {
    StructureOptions {
        max_function_lines: args.max_function_lines,
        max_function_complexity: args.max_function_complexity,
        max_nesting_depth: args.max_nesting_depth,
        max_function_parameters: args.max_function_parameters,
        max_type_lines: args.max_type_lines,
        max_type_members: args.max_type_members,
        max_imports: args.max_imports,
        max_public_items: args.max_public_items,
        max_functions_per_file: args.function_proliferation.max_functions_per_file,
        max_functions_per_100_lines: args.function_proliferation.max_functions_per_100_lines,
        max_small_function_ratio: args.function_proliferation.max_small_function_ratio,
        min_module_functions: args.min_module_functions,
        min_clustered_function_percent: args.min_clustered_function_percent,
        min_repeated_literal_occurrences: args.min_repeated_literal_occurrences,
        min_data_clump_occurrences: args.min_data_clump_occurrences,
        max_dir_files: args.max_dir_files,
        include_test_structure: false,
    }
}

pub(self) fn build_drift_options(args: &EffectiveConfig) -> ConceptDriftOptions {
    ConceptDriftOptions {
        min_repeated_occurrences: args.min_repeated_literal_occurrences,
        min_data_shape_occurrences: args.min_data_clump_occurrences,
        max_dir_files: args.max_dir_files,
        include_test_structure: false,
    }
}

pub(self) fn comment_hygiene_detections(sources: &[ParsedSourceFile]) -> Vec<DetectedEvidence> {
    sources
        .iter()
        .filter(|source| crate::lang::comments::supported(&source.file.path))
        .flat_map(|source| {
            crate::lang::comments::comments_from_tree(
                &source.tree,
                &source.file.display_path,
                &source.file.source,
                "",
            )
            .into_iter()
            .filter(|comment| !comment.suggestions.is_empty())
            .map(|comment| {
                DetectedEvidence::from(
                    DetectedEvidenceInput::new(
                        Rule::CommentHygiene,
                        comment.path,
                        Some(comment.line),
                        format!(
                            "Review comment: {}; hints do not authorize deletion",
                            comment.suggestions.join(", ")
                        ),
                        vec![],
                    )
                    .with_file_subject(),
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;

    #[test]
    fn every_codebase_rule_has_exactly_one_detector_dispatch_owner() {
        let mut scheduled = crate::detectors::structure::RULES.to_vec();
        scheduled.extend_from_slice(crate::detectors::drift::RULES);
        scheduled.extend_from_slice(crate::detectors::agent_signals::RULES);
        scheduled.extend([
            Rule::LargeFile,
            Rule::LargeDirectory,
            Rule::DebtMarker,
            Rule::DuplicateFile,
            Rule::CommentHygiene,
            Rule::UnusedFunction,
            Rule::DependencyCycle,
            Rule::DependencyHub,
            Rule::SimilarFunctions,
        ]);
        let unique = scheduled.iter().copied().collect::<BTreeSet<_>>();
        assert_eq!(scheduled.len(), unique.len());
        let registered = rule_registry()
            .iter()
            .filter(|spec| spec.analysis == reforge_schema::ANALYSIS_CODEBASE)
            .map(|spec| spec.kind)
            .collect::<BTreeSet<_>>();
        assert_eq!(unique, registered);
    }
}
