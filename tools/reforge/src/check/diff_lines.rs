use std::path::Path;

/// Group contiguous 1-based added diff lines into `(start_line, joined_text)` chunks.
pub(super) fn group_contiguous_added(lines: &[(usize, String)]) -> Vec<(usize, String)> {
    let mut groups: Vec<(usize, String)> = Vec::new();
    let mut prev_line: Option<usize> = None;
    for (line_no, text) in lines {
        let contiguous = prev_line.is_some_and(|prev| *line_no == prev + 1);
        if contiguous && let Some((_, chunk)) = groups.last_mut() {
            chunk.push('\n');
            chunk.push_str(text);
        } else {
            groups.push((*line_no, text.clone()));
        }
        prev_line = Some(*line_no);
    }
    groups
}

/// Sanitize added diff lines via `strip_source` (e.g. stripping comments or comments+strings).
///
/// When the full file is readable under `root`, strips the entire source file once so multi-line
/// comment/string context across hunks is preserved. Otherwise strips each contiguous added chunk.
pub(super) fn sanitize_added_lines(
    root: Option<&Path>,
    rel_path: &str,
    added_lines: &[(usize, String)],
    strip_source: impl Fn(&Path, &str) -> String,
) -> Vec<(usize, String)> {
    let path = Path::new(rel_path);
    if let Some(source) = root.and_then(|base| std::fs::read_to_string(base.join(path)).ok()) {
        let stripped = strip_source(path, &source);
        let lines: Vec<&str> = stripped.split('\n').collect();
        return added_lines
            .iter()
            .filter_map(|(line_no, _)| {
                lines
                    .get(line_no.saturating_sub(1))
                    .map(|line| (*line_no, (*line).to_string()))
            })
            .collect();
    }

    let mut out = Vec::with_capacity(added_lines.len());
    for (start_line, chunk) in group_contiguous_added(added_lines) {
        let stripped = strip_source(path, &chunk);
        for (offset, line) in stripped.split('\n').enumerate() {
            out.push((start_line + offset, line.to_string()));
        }
    }
    out
}
