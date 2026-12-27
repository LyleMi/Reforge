use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};

use crate::detectors::similarity::{
    ParsedSourceFile, SimilarFunctionProgress, SourceFile, parse_source_file,
};
use crate::detectors::structure::is_supported_structure_source;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::execution::EffectiveConfig;
use crate::model::{
    ChurnFileMetric, DetectedEvidence, DetectedMeasurement, DirectoryRawMetric, FileRawMetric,
    FunctionRawMetric, MetricId, ParseFailure, ParseFailureReason, RawMetrics, Rule, SourceFailure,
    TypeRawMetric,
};
use crate::pathing::{display_path, strip_verbatim_prefix};

use super::asmdef::{AsmdefCache, is_csharp_test_source, is_test_path_with_cache};
use super::coverage::detected_language;
use super::plan::is_supported_source;
use super::progress::{ProgressEvent, ProgressSink};
use super::{ExecutionPlan, WorkspaceIndex, WorkspacePlan};

mod outline;
mod parse_cache;
mod source;

use outline::extract_lightweight_outline;

pub(super) fn resolve_scan_root(args: &EffectiveConfig) -> Result<PathBuf> {
    let canonical = args
        .path
        .canonicalize()
        .with_context(|| format!("failed to resolve path {}", args.path.display()))?;
    Ok(strip_verbatim_prefix(&canonical))
}

pub(super) fn report_scan_start(
    progress: &mut dyn ProgressSink,
    root: &Path,
    total_source_files: Option<usize>,
) {
    match total_source_files {
        Some(total) => progress.report(&format!(
            "Scanning {} ({total} source {})",
            display_path(root),
            pluralize(total, "file")
        )),
        None => progress.report(&format!("Scanning {}", display_path(root))),
    }
}

#[derive(Clone, Copy)]
pub(super) struct WorkspaceScanOptions<'a> {
    pub(super) root: &'a Path,
    pub(super) execution: ExecutionPlan,
    pub(super) total_source_files: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct FileScanOptions {
    max_file_lines: usize,
    execution: ExecutionPlan,
}

enum ScannedFileOutcome {
    Skipped,
    SourceFailure(SourceFailure),
    Analyzed {
        file_metric: FileRawMetric,
        functions: Vec<FunctionRawMetric>,
        types: Vec<TypeRawMetric>,
        detections: Vec<DetectedEvidence>,
        source_file: SourceFile,
        parsed: Option<ParsedSourceFile>,
        parse_failure: Option<ParseFailure>,
    },
}

pub(super) fn scan_sources(
    mut source_plan: WorkspacePlan,
    args: &EffectiveConfig,
    options: WorkspaceScanOptions<'_>,
    progress: &mut dyn ProgressSink,
    scan: &mut WorkspaceIndex,
) -> Result<()> {
    scan.ignore_policy_digest = source_plan.ignore_policy_digest.clone();
    scan.stats.directories_scanned = source_plan.directories_scanned;
    scan.stats.source_files_discovered = source_plan.source_files.len();
    source_plan.source_files.sort();

    let file_options = FileScanOptions {
        max_file_lines: args.max_file_lines,
        execution: options.execution,
    };
    let files = &source_plan.source_files;
    let outcomes = scan_files_parallel(options.root, files, file_options)?;

    for (index, (path, outcome)) in files.iter().zip(outcomes).enumerate() {
        record_file_outcome(scan, outcome);
        report_file_scan_progress(progress, index + 1, options.total_source_files, path);
    }

    if options.execution.codebase {
        scan_directories(
            &source_plan.directory_source_files,
            args.max_dir_files,
            &mut scan.raw_metrics,
            &mut scan.detections,
        );
    }
    Ok(())
}

fn record_file_outcome(scan: &mut WorkspaceIndex, outcome: ScannedFileOutcome) {
    match outcome {
        ScannedFileOutcome::Skipped => {}
        ScannedFileOutcome::SourceFailure(failure) => {
            scan.source_failures.push(failure);
        }
        ScannedFileOutcome::Analyzed {
            file_metric,
            functions,
            types,
            detections,
            source_file,
            parsed,
            parse_failure,
        } => {
            scan.stats.source_files_analyzed += 1;
            scan.raw_metrics.files.push(file_metric);
            scan.raw_metrics.functions.extend(functions);
            scan.raw_metrics.types.extend(types);
            scan.detections.extend(detections);
            if let Some(parsed) = parsed {
                scan.parsed_sources.push(parsed);
            }
            if let Some(failure) = parse_failure {
                scan.parse_failures.push(failure);
            }
            scan.codebase_sources.push(source_file);
        }
    }
}

fn scan_files_parallel(
    root: &Path,
    files: &[PathBuf],
    options: FileScanOptions,
) -> Result<Vec<ScannedFileOutcome>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let cache = Mutex::new(parse_cache::ParseCache::default());
    let asmdef_cache = Mutex::new(AsmdefCache::new(root));
    let worker_count = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .min(files.len());

    if worker_count <= 1 || files.len() <= 4 {
        return files
            .iter()
            .map(|path| {
                if !is_supported_source(path) {
                    return Ok(ScannedFileOutcome::Skipped);
                }
                scan_single_file(path, options, &cache, &asmdef_cache)
            })
            .collect();
    }

    let next_index = AtomicUsize::new(0);
    let indexed_results: Vec<Vec<(usize, Result<ScannedFileOutcome>)>> =
        std::thread::scope(|scope| {
            let handles = (0..worker_count)
                .map(|_| {
                    scope.spawn(|| {
                        let mut local = Vec::new();
                        loop {
                            let idx = next_index.fetch_add(1, Ordering::Relaxed);
                            if idx >= files.len() {
                                break;
                            }
                            let outcome = if !is_supported_source(&files[idx]) {
                                Ok(ScannedFileOutcome::Skipped)
                            } else {
                                scan_single_file(&files[idx], options, &cache, &asmdef_cache)
                            };
                            local.push((idx, outcome));
                        }
                        local
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("file scanner worker panicked"))
                .collect()
        });

    let mut ordered = indexed_results
        .into_iter()
        .flatten()
        .collect::<Vec<(usize, Result<ScannedFileOutcome>)>>();
    ordered.sort_by_key(|(idx, _)| *idx);
    ordered.into_iter().map(|(_, outcome)| outcome).collect()
}

fn scan_single_file(
    path: &Path,
    options: FileScanOptions,
    cache: &Mutex<parse_cache::ParseCache>,
    asmdef_cache: &Mutex<AsmdefCache>,
) -> Result<ScannedFileOutcome> {
    let source_file = match load_source_file(path) {
        Ok(file) => file,
        Err(failure) => return Ok(ScannedFileOutcome::SourceFailure(failure)),
    };
    analyze_loaded_source_file(source_file, options, cache, asmdef_cache)
}

fn load_source_file(path: &Path) -> std::result::Result<SourceFile, SourceFailure> {
    let display = display_path(path);
    match source::read_source(path) {
        Ok(source_text) => Ok(SourceFile {
            path: path.to_path_buf(),
            display_path: display,
            source: Arc::from(source_text),
        }),
        Err(reason) => Err(SourceFailure {
            path: display,
            reason,
        }),
    }
}

fn analyze_loaded_source_file(
    source_file: SourceFile,
    options: FileScanOptions,
    cache: &Mutex<parse_cache::ParseCache>,
    asmdef_cache: &Mutex<AsmdefCache>,
) -> Result<ScannedFileOutcome> {
    let is_test = is_test_path_with_cache(&source_file.path, asmdef_cache)
        || is_csharp_test_source(&source_file.path, &source_file.source);
    let (file_metric, detections) = collect_file_observations(
        &source_file.display_path,
        &source_file.source,
        is_test,
        options,
    );

    let (source_file, parsed, parse_failure) =
        if should_parse_for_plan(&source_file.path, options.execution) {
            let (source_file, parsed) = parse_with_shared_cache(source_file, cache)?;
            let failure = (parsed.is_none() && is_supported_structure_source(&source_file.path))
                .then(|| ParseFailure {
                    path: source_file.display_path.clone(),
                    language: detected_language(&source_file.path)
                        .unwrap_or_else(|| "unknown".into()),
                    reason: ParseFailureReason::SyntaxError,
                });
            (source_file, parsed, failure)
        } else {
            (source_file, None, None)
        };

    let (functions, types) = if !options.execution.collect_raw_metrics {
        parsed.as_ref().map_or_else(
            || (Vec::new(), Vec::new()),
            |parsed| extract_lightweight_outline(parsed, is_test, options.execution.codebase),
        )
    } else {
        (Vec::new(), Vec::new())
    };

    Ok(ScannedFileOutcome::Analyzed {
        file_metric,
        functions,
        types,
        detections,
        source_file,
        parsed,
        parse_failure,
    })
}

fn should_parse_for_plan(path: &Path, execution: ExecutionPlan) -> bool {
    if !is_supported_structure_source(path) {
        return false;
    }
    if execution.codebase || execution.collect_raw_metrics {
        return true;
    }
    execution.dataflow
        && matches!(
            crate::lang::language_name_for_path(path),
            Some("rust" | "javascript" | "typescript" | "tsx" | "python")
        )
}

fn parse_with_shared_cache(
    file: SourceFile,
    cache: &Mutex<parse_cache::ParseCache>,
) -> Result<(SourceFile, Option<ParsedSourceFile>)> {
    let key = parse_cache::cache_key(&file);
    let file = {
        let guard = cache.lock().expect("parse cache mutex poisoned");
        match guard.lookup(&key, file) {
            Ok(hit) => return Ok(hit),
            Err(miss) => miss,
        }
    };
    let parsed = parse_source_file(file.clone())?;
    {
        let mut guard = cache.lock().expect("parse cache mutex poisoned");
        guard.insert(key, Arc::clone(&file.source), parsed.clone());
    }
    Ok((file, parsed))
}

fn report_file_scan_progress(
    progress: &mut dyn ProgressSink,
    completed: usize,
    total_source_files: Option<usize>,
    path: &Path,
) {
    if let Some(total) = total_source_files {
        let detail = display_path(path);
        progress.report_scan_progress(ProgressEvent {
            completed,
            total,
            detail: &detail,
        });
    }
}

pub(super) struct ScanSimilarityProgress<'a> {
    pub(super) progress: &'a mut dyn ProgressSink,
}

impl SimilarFunctionProgress for ScanSimilarityProgress<'_> {
    fn report_extract_progress(&mut self, completed: usize, total: usize, path: &str) {
        self.progress.report_analysis_progress(
            ProgressEvent {
                completed,
                total,
                detail: path,
            },
            "extracting candidates",
        );
    }

    fn report_compare_progress(&mut self, completed: usize, total: usize) {
        self.progress.report_analysis_progress(
            ProgressEvent {
                completed,
                total,
                detail: "",
            },
            "comparing candidates",
        );
    }
}

fn collect_file_observations(
    display_path: &str,
    source: &str,
    is_test: bool,
    options: FileScanOptions,
) -> (FileRawMetric, Vec<DetectedEvidence>) {
    let line_count = source.lines().count();
    let file_metric = FileRawMetric {
        path: display_path.to_string(),
        loc: line_count,
        imports: 0,
        public_items: 0,
        is_test,
        churn: ChurnFileMetric::default(),
    };
    let mut detections = Vec::new();

    if options.execution.codebase && line_count > options.max_file_lines {
        detections.push(DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::LargeFile,
                display_path,
                Some(1),
                format!("file has {line_count} lines; consider splitting responsibilities"),
                vec![DetectedMeasurement::threshold(
                    MetricId::FileLoc,
                    line_count,
                    options.max_file_lines,
                    "lines",
                )],
            )
            .with_file_subject(),
        ));
    }

    if options.execution.codebase {
        for (index, line) in source.lines().enumerate() {
            if has_debt_marker(line) {
                detections.push(DetectedEvidence::from(
                    DetectedEvidenceInput::new(
                        Rule::DebtMarker,
                        display_path,
                        Some(index + 1),
                        "technical-debt marker found",
                        Vec::new(),
                    )
                    .with_file_subject(),
                ));
            }
        }
    }

    (file_metric, detections)
}

fn scan_directories(
    directory_source_files: &BTreeMap<PathBuf, usize>,
    max_dir_files: usize,
    raw_metrics: &mut RawMetrics,
    detections: &mut Vec<DetectedEvidence>,
) {
    for (directory, file_count) in directory_source_files {
        raw_metrics.directories.push(DirectoryRawMetric {
            path: display_path(directory),
            source_files: *file_count,
        });
        if *file_count > max_dir_files {
            detections.push(DetectedEvidence::from(
                DetectedEvidenceInput::new(
                    Rule::LargeDirectory,
                    display_path(directory),
                    None,
                    format!(
                        "directory contains {file_count} source files; consider grouping related responsibilities"
                    ),
                    vec![DetectedMeasurement::threshold(
                        MetricId::DirectorySourceFiles,
                        *file_count,
                        max_dir_files,
                        "source files",
                    )],
                )
                .with_directory_subject(),
            ));
        }
    }
}

fn has_debt_marker(line: &str) -> bool {
    let trimmed = line.trim_start();
    let is_comment = trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with("<!--");

    if !is_comment {
        return false;
    }

    let normalized = trimmed.to_ascii_lowercase();
    normalized.contains("todo") || normalized.contains("fixme")
}

fn pluralize(count: usize, noun: &str) -> String {
    if count == 1 {
        noun.to_string()
    } else {
        format!("{noun}s")
    }
}

#[cfg(test)]
mod walk_tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn parallel_file_scan_preserves_deterministic_order() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "reforge-parallel-scan-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let mut files = Vec::new();
        for index in 0..12 {
            let path = root.join(format!("file_{index:02}.rs"));
            fs::write(&path, format!("fn func_{index}() {{ let x = {index}; }}\n")).unwrap();
            files.push(path);
        }
        files.sort();

        let options = FileScanOptions {
            max_file_lines: 800,
            execution: ExecutionPlan {
                codebase: true,
                dataflow: false,
                materialize_flow_ir: false,
                collect_raw_metrics: false,
                selected_rules: [false; Rule::ALL.len()],
            },
        };
        let first = scan_files_parallel(&root, &files, options).unwrap();
        let second = scan_files_parallel(&root, &files, options).unwrap();

        let extract_names = |outcomes: Vec<ScannedFileOutcome>| {
            outcomes
                .into_iter()
                .map(|outcome| match outcome {
                    ScannedFileOutcome::Analyzed {
                        file_metric,
                        functions,
                        ..
                    } => (file_metric.path, functions.len()),
                    _ => panic!("expected analyzed outcome"),
                })
                .collect::<Vec<_>>()
        };

        let first_names = extract_names(first);
        let second_names = extract_names(second);
        assert_eq!(first_names, second_names);
        assert_eq!(first_names.len(), 12);
        assert!(
            first_names
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0 && pair[0].1 == 1)
        );

        let _ = fs::remove_dir_all(root);
    }
}
