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

    fn detail_suffix(self) -> String {
        if self.detail.is_empty() {
            String::new()
        } else {
            format!(" {}", self.detail)
        }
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

    fn report_analysis_progress(&mut self, event: ProgressEvent<'_>, phase: &str) {
        if let Some(percent) = event.percent() {
            let detail = event.detail_suffix();
            self.report(&format!(
                "[{percent:>3}%] Analyzing similar functions: {phase} ({}/{}){detail}",
                event.completed, event.total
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
