use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result};

use crate::detectors::similarity::SimilarFunctionProgress;
use crate::detectors::structure::is_supported_structure_source;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::execution::EffectiveConfig;
use crate::index::{ParsedSourceFile, SourceFile, is_test_path, parse_source_file};
use crate::model::{
    ChurnFileMetric, DetectedEvidence, DetectedMeasurement, DirectoryRawMetric, FileRawMetric,
    FunctionRawMetric, MetricId, ParseFailure, ParseFailureReason, RawMetrics, Rule, SourceFailure,
    TypeRawMetric,
};
use crate::pathing::{display_path, strip_verbatim_prefix};

use super::coverage::detected_language;
use super::detection_control::{CommentStyle, extract_line_comment_segments};
use super::plan::is_supported_source;
use super::progress::{ProgressEvent, ProgressSink};
use super::{ExecutionPlan, WorkspaceIndex, WorkspacePlan};

mod outline;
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
pub(super) struct WorkspaceScanOptions {
    pub(super) execution: ExecutionPlan,
    pub(super) total_source_files: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct FileScanOptions {
    max_file_lines: usize,
    execution: ExecutionPlan,
}

struct AnalyzedFileOutcome {
    file_metric: FileRawMetric,
    functions: Vec<FunctionRawMetric>,
    types: Vec<TypeRawMetric>,
    detections: Vec<DetectedEvidence>,
    source_file: SourceFile,
    parsed: Option<ParsedSourceFile>,
    parse_failure: Option<ParseFailure>,
}

enum ScannedFileOutcome {
    Skipped,
    SourceFailure(SourceFailure),
    Analyzed(Box<AnalyzedFileOutcome>),
}

pub(super) fn scan_sources(
    mut source_plan: WorkspacePlan,
    args: &EffectiveConfig,
    options: WorkspaceScanOptions,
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
    let outcomes = scan_files_parallel(files, file_options)?;

    for (index, (path, outcome)) in files.iter().zip(outcomes).enumerate() {
        record_file_outcome(scan, outcome);
        report_file_scan_progress(progress, index + 1, options.total_source_files, path);
    }

    if options.execution.codebase {
        scan_directories(
            &source_plan.directory_source_files,
            args.max_dir_files,
            options.execution.wants(Rule::LargeDirectory),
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
        ScannedFileOutcome::Analyzed(analyzed) => {
            scan.stats.source_files_analyzed += 1;
            scan.raw_metrics.files.push(analyzed.file_metric);
            scan.raw_metrics.functions.extend(analyzed.functions);
            scan.raw_metrics.types.extend(analyzed.types);
            scan.detections.extend(analyzed.detections);
            if let Some(parsed) = analyzed.parsed {
                scan.parsed_sources.push(parsed);
            }
            if let Some(failure) = analyzed.parse_failure {
                scan.parse_failures.push(failure);
            }
            scan.codebase_sources.push(analyzed.source_file);
        }
    }
}

fn scan_files_parallel(
    files: &[PathBuf],
    options: FileScanOptions,
) -> Result<Vec<ScannedFileOutcome>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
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
                scan_single_file(path, options)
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
                                scan_single_file(&files[idx], options)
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

fn scan_single_file(path: &Path, options: FileScanOptions) -> Result<ScannedFileOutcome> {
    let source_file = match load_source_file(path) {
        Ok(file) => file,
        Err(failure) => return Ok(ScannedFileOutcome::SourceFailure(failure)),
    };
    analyze_loaded_source_file(source_file, options)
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
) -> Result<ScannedFileOutcome> {
    let is_test = is_test_path(&source_file.path);

    let (parsed, parse_failure) =
        if options.execution.should_parse_path(&source_file.path) {
            let parsed = parse_source_file(source_file.clone())?;
            let failure = (parsed.is_none() && is_supported_structure_source(&source_file.path))
                .then(|| ParseFailure {
                    path: source_file.display_path.clone(),
                    language: detected_language(&source_file.path)
                        .unwrap_or_else(|| "unknown".into()),
                    reason: ParseFailureReason::SyntaxError,
                });
            (parsed, failure)
        } else {
            (None, None)
        };

    let (file_metric, detections) = collect_file_observations(
        &source_file.display_path,
        &source_file.source,
        parsed.as_ref(),
        is_test,
        options,
    );

    // Always extract function/type outline identically regardless of `--metrics-output`.
    let (functions, types) = parsed.as_ref().map_or_else(
        || (Vec::new(), Vec::new()),
        |parsed| extract_lightweight_outline(parsed, is_test, options.execution.codebase),
    );

    Ok(ScannedFileOutcome::Analyzed(Box::new(
        AnalyzedFileOutcome {
            file_metric,
            functions,
            types,
            detections,
            source_file,
            parsed,
            parse_failure,
        },
    )))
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
    parsed: Option<&ParsedSourceFile>,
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

    if options.execution.wants(Rule::LargeFile) && line_count > options.max_file_lines {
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

    if options.execution.wants(Rule::DebtMarker) {
        for line in debt_marker_lines(display_path, source, parsed) {
            detections.push(DetectedEvidence::from(
                DetectedEvidenceInput::new(
                    Rule::DebtMarker,
                    display_path,
                    Some(line),
                    "technical-debt marker found",
                    Vec::new(),
                )
                .with_file_subject(),
            ));
        }
    }

    (file_metric, detections)
}

fn debt_marker_lines(
    display_path: &str,
    source: &str,
    parsed: Option<&ParsedSourceFile>,
) -> Vec<usize> {
    let mut lines = BTreeSet::new();
    if let Some(parsed) = parsed {
        let parsed_source = parsed.file.source.as_ref();
        for node in crate::lang::comments::collect_comment_nodes(&parsed.tree) {
            let start_line = node.start_position().row + 1;
            let text = &parsed_source[node.byte_range()];
            for (offset, line_text) in text.lines().enumerate() {
                if contains_debt_keyword(line_text) {
                    lines.insert(start_line + offset);
                }
            }
        }
    } else {
        let style = CommentStyle::for_path(display_path);
        let mut block_closer: Option<&'static str> = None;
        for (index, line) in source.lines().enumerate() {
            let segments = extract_line_comment_segments(line, style, &mut block_closer);
            if segments
                .iter()
                .any(|segment| contains_debt_keyword(segment))
            {
                lines.insert(index + 1);
            }
        }
    }
    lines.into_iter().collect()
}

fn contains_debt_keyword(text: &str) -> bool {
    let bytes = text.as_bytes();
    let lower = text.to_ascii_lowercase();
    for keyword in ["todo", "fixme"] {
        let mut offset = 0;
        while let Some(pos) = lower[offset..].find(keyword) {
            let start = offset + pos;
            let end = start + keyword.len();
            let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
            let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
            if left_ok && right_ok {
                return true;
            }
            offset = end;
        }
    }
    false
}

fn scan_directories(
    directory_source_files: &BTreeMap<PathBuf, usize>,
    max_dir_files: usize,
    emit_large_directory: bool,
    raw_metrics: &mut RawMetrics,
    detections: &mut Vec<DetectedEvidence>,
) {
    for (directory, file_count) in directory_source_files {
        raw_metrics.directories.push(DirectoryRawMetric {
            path: display_path(directory),
            source_files: *file_count,
        });
        if emit_large_directory && *file_count > max_dir_files {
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
                parse_all_codebase: true,
                selected_rules: [false; Rule::ALL.len()],
            },
        };
        let first = scan_files_parallel(&files, options).unwrap();
        let second = scan_files_parallel(&files, options).unwrap();

        let extract_names = |outcomes: Vec<ScannedFileOutcome>| {
            outcomes
                .into_iter()
                .map(|outcome| match outcome {
                    ScannedFileOutcome::Analyzed(analyzed) => {
                        (analyzed.file_metric.path, analyzed.functions.len())
                    }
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

    #[test]
    fn debt_marker_catches_inline_comments_and_ignores_multiplication_and_strings() {
        let rust_source = "\
fn calc(width: usize, todo_count: usize) -> usize {
    let label = \"// TODO: inside string\";
    let x = width
        * todo_count; // trailing note
    let y = x + 1; // TODO: optimize
    /*
     * FIXME: check overflow
     */
    y + label.len()
}
";
        let file = SourceFile::new("src/calc.rs", rust_source);
        let parsed = parse_source_file(file.clone()).unwrap();
        let lines = debt_marker_lines(&file.display_path, &file.source, parsed.as_ref());
        assert_eq!(lines, vec![5, 7]);

        let py_source = "msg = '# TODO not a comment'\nval = 2 * todo_weight  # FIXME: clamp\n";
        let py_file = SourceFile::new("src/calc.py", py_source);
        let py_parsed = parse_source_file(py_file.clone()).unwrap();
        assert_eq!(
            debt_marker_lines(&py_file.display_path, &py_file.source, py_parsed.as_ref()),
            vec![2]
        );

        // Unparsed fallback (C file without Tree-sitter core adapter).
        let c_source = "int f(int a, int todo_b) {\n  int x = a\n    * todo_b;\n  return x; // TODO: check\n}\n";
        assert_eq!(debt_marker_lines("src/calc.c", c_source, None), vec![4]);
    }

    #[test]
    fn skips_ast_parsing_and_debt_or_large_file_emission_when_unselected() {
        let mut selected = [false; Rule::ALL.len()];
        selected[Rule::LargeFile as usize] = true;
        let plan = ExecutionPlan {
            codebase: true,
            dataflow: false,
            materialize_flow_ir: false,
            collect_raw_metrics: false,
            parse_all_codebase: false,
            selected_rules: selected,
        };
        assert!(!plan.should_parse_path(Path::new("src/app.rs")));

        let source = SourceFile::new("src/big.rs", "// TODO: marker\nfn a() {}\nfn b() {}\n");
        let outcome = analyze_loaded_source_file(
            source,
            FileScanOptions {
                max_file_lines: 1,
                execution: plan,
            },
        )
        .unwrap();
        match outcome {
            ScannedFileOutcome::Analyzed(analyzed) => {
                assert!(analyzed.parsed.is_none());
                assert_eq!(analyzed.detections.len(), 1);
                assert_eq!(analyzed.detections[0].kind, Rule::LargeFile);
            }
            _ => panic!("expected analyzed outcome"),
        }
    }
}
