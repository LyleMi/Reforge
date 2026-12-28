use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::detectors::similarity::SourceFile;

pub(super) fn lean_import_modules(source: &str) -> Vec<Vec<String>> {
    let mut imports = Vec::new();
    let mut block_depth = 0usize;

    for line in source.lines() {
        let code = strip_lean_comments(line, &mut block_depth);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }
        if matches!(trimmed, "module" | "prelude") {
            continue;
        }
        if let Some(module) = parse_lean_import_line(trimmed) {
            imports.push(module);
            continue;
        }
        // Lean 4 requires all `import` commands to appear in the file header.
        break;
    }

    imports
}

pub(super) fn resolve_lean_dependencies(
    source: &SourceFile,
    root: &Path,
    index: &BTreeMap<PathBuf, String>,
    normalize: fn(&Path) -> PathBuf,
) -> Vec<String> {
    let search_roots = lean_search_roots(&source.path, root, normalize);
    let mut resolved = BTreeSet::new();

    for segments in lean_import_modules(&source.source) {
        for base in &search_roots {
            let mut candidate = base.clone();
            for segment in &segments {
                candidate.push(segment);
            }
            candidate.set_extension("lean");
            if let Some(target) = index.get(&normalize(&candidate))
                && target != &source.display_path
            {
                resolved.insert(target.clone());
                break;
            }
        }
    }

    resolved.into_iter().collect()
}

fn lean_search_roots(
    source_path: &Path,
    root: &Path,
    normalize: fn(&Path) -> PathBuf,
) -> Vec<PathBuf> {
    let normalized_root = normalize(root);
    let mut roots = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push_root = |path: PathBuf| {
        if seen.insert(path.clone()) {
            roots.push(path);
        }
    };

    if let Some(mut dir) = source_path.parent().map(normalize) {
        loop {
            push_root(dir.clone());
            if dir == normalized_root || !dir.pop() {
                break;
            }
        }
    }
    push_root(normalized_root.clone());
    push_root(normalize(&normalized_root.join("src")));
    roots
}

fn parse_lean_import_line(trimmed: &str) -> Option<Vec<String>> {
    let mut rest = trimmed;
    for modifier in ["public ", "meta "] {
        if let Some(tail) = rest.strip_prefix(modifier) {
            rest = tail.trim_start();
        }
    }
    let after_import = rest.strip_prefix("import ")?.trim_start();
    let after_all = after_import
        .strip_prefix("all ")
        .map_or(after_import, str::trim_start);
    let module_token = after_all.split_whitespace().next()?;
    let module_token = module_token.trim_start_matches('.');
    if module_token.is_empty() {
        return None;
    }
    let segments = module_token
        .split('.')
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    (!segments.is_empty()).then_some(segments)
}

fn strip_lean_comments(line: &str, block_depth: &mut usize) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;

    while i < bytes.len() {
        if *block_depth > 0 {
            if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'-') {
                *block_depth += 1;
                i += 2;
            } else if bytes[i] == b'-' && bytes.get(i + 1) == Some(&b'/') {
                *block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'-') {
            *block_depth += 1;
            i += 2;
            continue;
        }
        if bytes[i] == b'-' && bytes.get(i + 1) == Some(&b'-') {
            break;
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::scan_dependency_graph_report;
    use crate::detectors::similarity::SourceFile;
    use crate::model::Rule;

    #[test]
    fn resolves_lean_dependency_cycles_ignores_externals_and_exempts_module_roots() {
        let cycle_sources = vec![
            SourceFile::new(
                "proj/MyPkg/A.lean",
                "import Init\nimport Mathlib.Data.Nat.Basic\nimport MyPkg.B\ndef a := 1\n",
            ),
            SourceFile::new(
                "proj/MyPkg/B.lean",
                "/- block comment -/\nimport MyPkg.A -- trailing\ndef b := 2\n",
            ),
        ];
        let cycle_scan = scan_dependency_graph_report(&cycle_sources, Path::new("proj"));
        assert_eq!(cycle_scan.unresolved_edges, 0);
        assert_eq!(cycle_scan.snapshot.edges.len(), 2);
        assert!(
            cycle_scan
                .detections
                .iter()
                .any(|d| d.kind == Rule::DependencyCycle),
            "{:?}",
            cycle_scan.detections
        );

        let mut barrel_sources = vec![SourceFile::new(
            "proj/MyPkg.lean",
            "import MyPkg.A\nimport MyPkg.B\nimport MyPkg.C\nimport MyPkg.D\nimport MyPkg.E\nimport MyPkg.F\n",
        )];
        for name in ["A", "B", "C", "D", "E", "F", "Quiet"] {
            barrel_sources.push(SourceFile::new(
                &format!("proj/MyPkg/{name}.lean"),
                "def v := 1\n",
            ));
        }
        let barrel_scan = scan_dependency_graph_report(&barrel_sources, Path::new("proj"));
        assert_eq!(barrel_scan.snapshot.edges.len(), 6);
        assert!(
            barrel_scan
                .detections
                .iter()
                .all(|d| d.kind != Rule::DependencyHub),
            "Lean barrel module root MyPkg.lean must not be flagged as DependencyHub: {:?}",
            barrel_scan.detections
        );
    }
}
