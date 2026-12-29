use crate::evidence_analysis::DetectedEvidenceInput;
use crate::index::SourceFile;
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, Rule};

pub(crate) const RULES: &[Rule] = &[Rule::LargeFile];

pub(crate) fn scan_file_hygiene(
    sources: &[SourceFile],
    max_file_lines: usize,
    wanted: impl Fn(Rule) -> bool,
) -> Vec<DetectedEvidence> {
    if !wanted(Rule::LargeFile) {
        return Vec::new();
    }

    let mut detections = Vec::new();
    for source in sources {
        let line_count = source.source.lines().count();
        if line_count > max_file_lines {
            detections.push(DetectedEvidence::from(
                DetectedEvidenceInput::new(
                    Rule::LargeFile,
                    &source.display_path,
                    Some(1),
                    format!("file has {line_count} lines; consider splitting responsibilities"),
                    vec![DetectedMeasurement::threshold(
                        MetricId::FileLoc,
                        line_count,
                        max_file_lines,
                        "lines",
                    )],
                )
                .with_file_subject(),
            ));
        }
    }
    detections
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_rule_selection_for_large_file() {
        let source = SourceFile::new("src/big.rs", "fn a() {}\nfn b() {}\n");
        let only_large = scan_file_hygiene(std::slice::from_ref(&source), 1, |rule| {
            rule == Rule::LargeFile
        });
        assert_eq!(only_large.len(), 1);
        assert_eq!(only_large[0].kind, Rule::LargeFile);
        assert_eq!(only_large[0].path, "src/big.rs");

        let skipped = scan_file_hygiene(std::slice::from_ref(&source), 1, |_| false);
        assert!(skipped.is_empty());
    }
}
