use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;

use crate::index::SourceFile;
use crate::model::{DirectoryRawMetric, RawMetrics, SourceFailure, SourceFailureReason};
use crate::pathing::{display_path, normalize_lookup_path, relative_path};

use super::file_analysis::{ScannedFileOutcome, analyze_loaded_source_file, is_supported_source};
use super::progress::{ProgressSink, report_file_scan_progress};
use super::{ExecutionPlan, WorkspaceIndex, WorkspacePlan};

pub(super) fn scan_sources(
    root: &Path,
    mut source_plan: WorkspacePlan,
    execution: ExecutionPlan,
    total_source_files: Option<usize>,
    progress: &mut dyn ProgressSink,
    source_overrides: &BTreeMap<PathBuf, Option<String>>,
    scan: &mut WorkspaceIndex,
) -> Result<()> {
    scan.ignore_policy_digest = source_plan.ignore_policy_digest.clone();
    scan.stats.directories_scanned = source_plan.directories_scanned;
    scan.stats.source_files_discovered = source_plan.source_files.len();
    scan.source_failures.extend(source_plan.source_failures);
    source_plan.source_files.sort();

    let files = &source_plan.source_files;
    let outcomes = scan_files_parallel(root, files, execution, source_overrides)?;

    for (index, (path, outcome)) in files.iter().zip(outcomes).enumerate() {
        record_file_outcome(scan, outcome);
        report_file_scan_progress(progress, index + 1, total_source_files, path);
    }

    if execution.codebase {
        scan_directories(
            root,
            &source_plan.directory_source_files,
            &mut scan.raw_metrics,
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
    root: &Path,
    files: &[PathBuf],
    execution: ExecutionPlan,
    source_overrides: &BTreeMap<PathBuf, Option<String>>,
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
                scan_single_file(root, path, execution, source_overrides)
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
                                scan_single_file(root, &files[idx], execution, source_overrides)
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
    root: &Path,
    path: &Path,
    execution: ExecutionPlan,
    source_overrides: &BTreeMap<PathBuf, Option<String>>,
) -> Result<ScannedFileOutcome> {
    let norm = normalize_lookup_path(path);
    if let Some(entry) = source_overrides.get(&norm) {
        let Some(text) = entry else {
            return Ok(ScannedFileOutcome::Skipped);
        };
        let display = relative_path(root, &display_path(path));
        let source_file = SourceFile {
            path: path.to_path_buf(),
            display_path: display,
            source: Arc::from(text.as_str()),
        };
        return analyze_loaded_source_file(source_file, execution);
    }
    let source_file = match load_source_file(root, path) {
        Ok(file) => file,
        Err(failure) => return Ok(ScannedFileOutcome::SourceFailure(failure)),
    };
    analyze_loaded_source_file(source_file, execution)
}

fn load_source_file(root: &Path, path: &Path) -> std::result::Result<SourceFile, SourceFailure> {
    let display = relative_path(root, &display_path(path));
    match read_source(path) {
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

fn read_source(path: &Path) -> std::result::Result<String, SourceFailureReason> {
    let bytes = fs::read(path).map_err(|_| SourceFailureReason::IoError)?;
    if bytes.starts_with(&[0xef, 0xbb, 0xbf])
        || bytes.starts_with(&[0xff, 0xfe])
        || bytes.starts_with(&[0xfe, 0xff])
        || bytes.starts_with(&[0x00, 0x00, 0xfe, 0xff])
    {
        decode_source(&bytes)
    } else {
        String::from_utf8(bytes).map_err(|_| SourceFailureReason::UnsupportedEncoding)
    }
}

fn decode_source(bytes: &[u8]) -> std::result::Result<String, SourceFailureReason> {
    if bytes.starts_with(&[0xff, 0xfe, 0x00, 0x00]) || bytes.starts_with(&[0x00, 0x00, 0xfe, 0xff])
    {
        return Err(SourceFailureReason::UnsupportedEncoding);
    }
    if let Some(payload) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8(payload.to_vec())
            .map_err(|_| SourceFailureReason::InvalidEncoding);
    }
    if let Some(payload) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return decode_utf16(payload, u16::from_le_bytes);
    }
    if let Some(payload) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return decode_utf16(payload, u16::from_be_bytes);
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| SourceFailureReason::UnsupportedEncoding)
}

fn decode_utf16(
    bytes: &[u8],
    decode_unit: fn([u8; 2]) -> u16,
) -> std::result::Result<String, SourceFailureReason> {
    let (chunks, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(SourceFailureReason::InvalidEncoding);
    }
    let units = chunks.iter().copied().map(decode_unit).collect::<Vec<_>>();
    String::from_utf16(&units).map_err(|_| SourceFailureReason::InvalidEncoding)
}

fn scan_directories(
    root: &Path,
    directory_source_files: &BTreeMap<PathBuf, usize>,
    raw_metrics: &mut RawMetrics,
) {
    for (directory, file_count) in directory_source_files {
        raw_metrics.directories.push(DirectoryRawMetric {
            path: relative_path(root, &display_path(directory)),
            source_files: *file_count,
        });
    }
}

#[cfg(test)]
mod walk_tests {
    use super::*;
    use crate::model::Rule;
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

        let execution = ExecutionPlan {
            codebase: true,
            collect_raw_metrics: false,
            parse_all_codebase: true,
            selected_rules: [false; Rule::ALL.len()],
        };
        let empty = BTreeMap::new();
        let first = scan_files_parallel(&root, &files, execution, &empty).unwrap();
        let second = scan_files_parallel(&root, &files, execution, &empty).unwrap();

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
        assert_eq!(first_names[0].0, "file_00.rs");
        assert!(
            first_names
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0 && pair[0].1 == 1)
        );

        let single_file = load_source_file(&files[0], &files[0]).unwrap();
        assert_eq!(single_file.display_path, "file_00.rs");
        assert_eq!(single_file.path, files[0]);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn decodes_supported_unicode_encodings() {
        assert_eq!(decode_source(b"fn plain() {}"), Ok("fn plain() {}".into()));
        assert_eq!(
            decode_source(b"\xef\xbb\xbffn bom() {}"),
            Ok("fn bom() {}".into())
        );
        let text = "fn wide() {}";
        let mut little = vec![0xff, 0xfe];
        little.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let mut big = vec![0xfe, 0xff];
        big.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        assert_eq!(decode_source(&little), Ok(text.into()));
        assert_eq!(decode_source(&big), Ok(text.into()));
    }

    #[test]
    fn classifies_unsupported_and_invalid_encodings() {
        assert_eq!(
            decode_source(&[0x80]),
            Err(SourceFailureReason::UnsupportedEncoding)
        );
        assert_eq!(
            decode_source(&[0xff, 0xfe, 0x00]),
            Err(SourceFailureReason::InvalidEncoding)
        );
        assert_eq!(
            decode_source(&[0xef, 0xbb, 0xbf, 0x80]),
            Err(SourceFailureReason::InvalidEncoding)
        );
        assert_eq!(
            decode_source(&[0xff, 0xfe, 0x00, 0x00, b'a', 0x00, 0x00, 0x00]),
            Err(SourceFailureReason::UnsupportedEncoding)
        );
        assert_eq!(
            decode_source(&[0x00, 0x00, 0xfe, 0xff, 0x00, 0x00, 0x00, b'a']),
            Err(SourceFailureReason::UnsupportedEncoding)
        );
    }

    #[test]
    fn classifies_file_read_errors() {
        let missing =
            std::env::temp_dir().join(format!("reforge-missing-source-{}", std::process::id()));
        assert_eq!(read_source(&missing), Err(SourceFailureReason::IoError));
    }
}
