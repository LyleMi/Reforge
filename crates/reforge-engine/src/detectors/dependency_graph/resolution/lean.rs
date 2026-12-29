use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::index::ParsedSourceFile;
use crate::lang::is_comment_node_kind;
use crate::pathing::normalize_lookup_path;

pub(super) fn resolve_lean_dependencies(
    parsed: &ParsedSourceFile,
    root: &Path,
    index: &BTreeMap<PathBuf, String>,
) -> Vec<String> {
    let source = &parsed.file;
    let search_roots = lean_search_roots(&source.path, root);
    let mut resolved = BTreeSet::new();

    for segments in lean_import_modules(&parsed.tree, source.source.as_ref()) {
        for base in &search_roots {
            let mut candidate = base.clone();
            for segment in &segments {
                candidate.push(segment);
            }
            candidate.set_extension("lean");
            if let Some(target) = index.get(&normalize_lookup_path(&candidate))
                && target != &source.display_path
            {
                resolved.insert(target.clone());
                break;
            }
        }
    }

    resolved.into_iter().collect()
}

fn lean_import_modules(tree: &tree_sitter::Tree, source: &str) -> Vec<Vec<String>> {
    let mut imports = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if matches!(node.kind(), "import" | "import_cmd") {
            if let Some(segments) = extract_lean_import_segments(node, source) {
                imports.push(segments);
            }
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.named_children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    imports
}

fn extract_lean_import_segments(node: tree_sitter::Node<'_>, source: &str) -> Option<Vec<String>> {
    let mut cursor = node.walk();
    let module_token = node
        .named_children(&mut cursor)
        .filter(|child| !is_comment_node_kind(child.kind()))
        .filter_map(|child| child.utf8_text(source.as_bytes()).ok())
        .map(str::trim)
        .find(|token| !token.is_empty() && !matches!(*token, "public" | "meta" | "all"))?;
    let module_token = module_token.trim_start_matches('.');
    let segments = module_token
        .split('.')
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    (!segments.is_empty()).then_some(segments)
}

fn lean_search_roots(source_path: &Path, root: &Path) -> Vec<PathBuf> {
    let normalized_root = normalize_lookup_path(root);
    let mut roots = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push_root = |path: PathBuf| {
        if seen.insert(path.clone()) {
            roots.push(path);
        }
    };

    if let Some(mut dir) = source_path.parent().map(normalize_lookup_path) {
        loop {
            push_root(dir.clone());
            if dir == normalized_root || !dir.pop() {
                break;
            }
        }
    }
    push_root(normalized_root.clone());
    push_root(normalize_lookup_path(&normalized_root.join("src")));
    roots
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::super::scan_dependency_graph_report;
    use crate::index::SourceFile;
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
    }
}
