use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;

use crate::index::SourceFile;
use crate::model::{DirectoryRawMetric, SourceFailure, SourceFailureReason};
use crate::pathing::{display_path, normalize_lookup_path, relative_path};

use super::file_analysis::{ScannedFileOutcome, analyze_loaded_source_file, is_supported_source};
use super::progress::{ProgressSink, report_file_scan_progress};
use super::{ExecutionPlan, SourceOverrides, WorkspaceIndex, WorkspacePlan};

pub(super) fn scan_sources(
    root: &Path,
    mut source_plan: WorkspacePlan,
    execution: ExecutionPlan,
    total_source_files: Option<usize>,
    progress: &mut dyn ProgressSink,
    source_overrides: &SourceOverrides,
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
    scan.source_failures
        .sort_by(|l, r| l.path.cmp(&r.path).then_with(|| l.reason.cmp(&r.reason)));

    if execution.codebase {
        for (dir, count) in &source_plan.directory_source_files {
            scan.raw_metrics.directories.push(DirectoryRawMetric {
                path: relative_path(root, &display_path(dir)),
                source_files: *count,
            });
        }
    }
    Ok(())
}

fn record_file_outcome(scan: &mut WorkspaceIndex, outcome: ScannedFileOutcome) {
    match outcome {
        ScannedFileOutcome::Skipped => {}
        ScannedFileOutcome::SourceFailure(failure) => scan.source_failures.push(failure),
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
    source_overrides: &SourceOverrides,
) -> Result<Vec<ScannedFileOutcome>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let workers = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .min(files.len());
    let scan_one = |path: &Path| {
        if !is_supported_source(path) {
            Ok(ScannedFileOutcome::Skipped)
        } else {
            scan_single_file(root, path, execution, source_overrides)
        }
    };
    if workers <= 1 || files.len() <= 4 {
        return files.iter().map(|p| scan_one(p)).collect();
    }

    let next_index = AtomicUsize::new(0);
    let results: Vec<Vec<(usize, Result<ScannedFileOutcome>)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut local = Vec::new();
                    while let idx = next_index.fetch_add(1, Ordering::Relaxed)
                        && idx < files.len()
                    {
                        local.push((idx, scan_one(&files[idx])));
                    }
                    local
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("file scanner worker panicked"))
            .collect()
    });
    let mut ordered: Vec<_> = results.into_iter().flatten().collect();
    ordered.sort_by_key(|(idx, _)| *idx);
    ordered.into_iter().map(|(_, outcome)| outcome).collect()
}

fn scan_single_file(
    root: &Path,
    path: &Path,
    execution: ExecutionPlan,
    source_overrides: &SourceOverrides,
) -> Result<ScannedFileOutcome> {
    let display = relative_path(root, &display_path(path));
    let text_result = match source_overrides.get(&normalize_lookup_path(path)) {
        Some(None) => return Ok(ScannedFileOutcome::Skipped),
        Some(Some(bytes)) => decode_source_bytes(bytes),
        None => fs::read(path)
            .map_err(|_| SourceFailureReason::IoError)
            .and_then(|bytes| decode_source_bytes(&bytes)),
    };
    match text_result {
        Ok(text) => analyze_loaded_source_file(
            SourceFile {
                path: path.to_path_buf(),
                display_path: display,
                source: Arc::from(text),
            },
            execution,
        ),
        Err(reason) => Ok(ScannedFileOutcome::SourceFailure(SourceFailure {
            path: display,
            reason,
        })),
    }
}

pub(crate) fn decode_source_bytes(
    bytes: &[u8],
) -> std::result::Result<String, SourceFailureReason> {
    if bytes.starts_with(&[0xff, 0xfe, 0x00, 0x00]) || bytes.starts_with(&[0x00, 0x00, 0xfe, 0xff])
    {
        return Err(SourceFailureReason::UnsupportedEncoding);
    }
    if let Some(payload) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return std::str::from_utf8(payload)
            .map(ToOwned::to_owned)
            .map_err(|_| SourceFailureReason::InvalidEncoding);
    }
    if let Some(payload) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return decode_utf16(payload, u16::from_le_bytes);
    }
    if let Some(payload) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return decode_utf16(payload, u16::from_be_bytes);
    }
    std::str::from_utf8(bytes)
        .map(ToOwned::to_owned)
        .map_err(|_| SourceFailureReason::UnsupportedEncoding)
}

fn decode_utf16(
    bytes: &[u8],
    decode_unit: fn([u8; 2]) -> u16,
) -> std::result::Result<String, SourceFailureReason> {
    let (chunks, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(SourceFailureReason::InvalidEncoding);
    }
    let units: Vec<u16> = chunks.iter().copied().map(decode_unit).collect();
    String::from_utf16(&units).map_err(|_| SourceFailureReason::InvalidEncoding)
}

#[cfg(test)]
mod walk_tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::model::Rule;

    #[test]
    fn parallel_scan_preserves_order_and_decodes_encodings_and_overrides() {
        let root = std::env::temp_dir().join(format!("reforge-walk-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let mut files: Vec<PathBuf> = (0..10)
            .map(|i| {
                let p = root.join(format!("file_{i:02}.rs"));
                fs::write(&p, format!("fn f_{i}() {{ let x = {i}; }}\n")).unwrap();
                p
            })
            .collect();
        files.sort();

        let mut selected = [false; Rule::ALL.len()];
        selected[Rule::LongFunction as usize] = true;
        let exec = ExecutionPlan {
            codebase: true,
            collect_raw_metrics: false,
            selected_rules: selected,
        };
        let names = |outcomes: Vec<ScannedFileOutcome>| -> Vec<String> {
            outcomes
                .into_iter()
                .map(|o| match o {
                    ScannedFileOutcome::Analyzed(a) => a.file_metric.path,
                    _ => panic!("expected analyzed"),
                })
                .collect()
        };
        let first = names(scan_files_parallel(&root, &files, exec, &Default::default()).unwrap());
        let second = names(scan_files_parallel(&root, &files, exec, &Default::default()).unwrap());
        assert_eq!(first, second);
        assert!(first.windows(2).all(|w| w[0] < w[1]));

        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend("pub fn w() {}\n".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(
            decode_source_bytes(b"\xef\xbb\xbffn a() {}"),
            Ok("fn a() {}".into())
        );
        assert_eq!(decode_source_bytes(&utf16), Ok("pub fn w() {}\n".into()));
        assert_eq!(
            decode_source_bytes(&[0x80]),
            Err(SourceFailureReason::UnsupportedEncoding)
        );
        assert_eq!(
            decode_source_bytes(&[0xff, 0xfe, 0x00]),
            Err(SourceFailureReason::InvalidEncoding)
        );
        assert_eq!(
            decode_source_bytes(&[0xff, 0xfe, 0x00, 0x00, b'a']),
            Err(SourceFailureReason::UnsupportedEncoding)
        );

        let overrides = SourceOverrides::new(
            &BTreeMap::from([
                (normalize_lookup_path(&root.join("wide.rs")), Some(utf16)),
                (
                    normalize_lookup_path(&root.join("bad.rs")),
                    Some(vec![0x80, 0xff]),
                ),
            ]),
            &root,
            None,
        );
        assert!(matches!(
            scan_single_file(&root, &root.join("wide.rs"), exec, &overrides).unwrap(),
            ScannedFileOutcome::Analyzed(a) if a.functions.len() == 1
        ));
        assert!(matches!(
            scan_single_file(&root, &root.join("bad.rs"), exec, &overrides).unwrap(),
            ScannedFileOutcome::SourceFailure(f) if f.reason == SourceFailureReason::UnsupportedEncoding
        ));
        assert!(matches!(
            scan_single_file(&root, &root.join("missing.rs"), exec, &Default::default()).unwrap(),
            ScannedFileOutcome::SourceFailure(f) if f.reason == SourceFailureReason::IoError
        ));
        let _ = fs::remove_dir_all(root);
    }
}
