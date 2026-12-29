use std::path::Path;

use crate::pathing::display_path;

const PERCENT_SCALE: usize = 100;

#[derive(Debug, Clone, Copy)]
pub(crate) struct ProgressEvent<'a> {
    pub(super) completed: usize,
    pub(super) total: usize,
    pub(super) detail: &'a str,
}

impl ProgressEvent<'_> {
    fn percent(self) -> Option<usize> {
        (self.total != 0).then(|| self.completed.saturating_mul(PERCENT_SCALE) / self.total)
    }
}

pub(crate) trait ProgressSink {
    fn report(&mut self, message: &str);

    fn report_scan_progress(&mut self, event: ProgressEvent<'_>) {
        if let Some(percent) = event.percent() {
            self.report(&format!(
                "[{percent:>3}%] Scanning source files ({}/{}) {}",
                event.completed, event.total, event.detail
            ));
        }
    }

    fn wants_detailed_progress(&self) -> bool {
        false
    }

    fn finish(&mut self) {}
}

pub struct NoopProgress;

impl ProgressSink for NoopProgress {
    fn report(&mut self, _message: &str) {}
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

pub(super) fn report_file_scan_progress(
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

fn pluralize(count: usize, noun: &str) -> String {
    if count == 1 {
        noun.to_string()
    } else {
        format!("{noun}s")
    }
}
