use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::index::ParsedSourceFile;
use crate::lang::{is_comment_node_kind, push_named_children};
use crate::pathing::normalize_lookup_path;

pub(super) fn resolve_lean_dependencies(
    parsed: &ParsedSourceFile,
    root: &Path,
    index: &BTreeMap<PathBuf, String>,
) -> Vec<String> {
    let source = &parsed.file;
    let search_roots = lean_search_roots(&source.path, root, index);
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
            imports.extend(extract_lean_import_segments(node, source));
            collect_same_line_lean_import_continuations(node, source, &mut imports);
            continue;
        }
        push_named_children(node, &mut stack);
    }
    imports
}

fn extract_lean_import_segments(node: tree_sitter::Node<'_>, source: &str) -> Vec<Vec<String>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| !is_comment_node_kind(child.kind()))
        .filter_map(|child| child.utf8_text(source.as_bytes()).ok())
        .map(str::trim)
        .filter(|token| !token.is_empty() && !matches!(*token, "public" | "meta" | "all"))
        .filter_map(split_lean_module_token)
        .collect()
}

/// `sloplint-grammar-lean` parses a single module per `import` node, so additional
/// modules on the same line (`import A B C`) appear as trailing same-line siblings
/// (`custom_command`, `ERROR`, or `identifier`).
fn collect_same_line_lean_import_continuations(
    import_node: tree_sitter::Node<'_>,
    source: &str,
    out: &mut Vec<Vec<String>>,
) {
    let mut push_node = |node: tree_sitter::Node<'_>| {
        if let Ok(text) = node.utf8_text(source.as_bytes())
            && let Some(segments) = split_lean_module_token(text.trim())
        {
            out.push(segments);
        }
    };
    let import_row = import_node.end_position().row;
    let mut next = import_node.next_named_sibling();
    while let Some(sibling) = next {
        if sibling.start_position().row != import_row {
            break;
        }
        if is_comment_node_kind(sibling.kind()) {
            next = sibling.next_named_sibling();
            continue;
        }
        match sibling.kind() {
            "custom_command" | "ERROR" => {
                let mut cursor = sibling.walk();
                for child in sibling.named_children(&mut cursor) {
                    if child.start_position().row != import_row {
                        break;
                    }
                    if matches!(child.kind(), "custom_command_head" | "identifier") {
                        push_node(child);
                    }
                }
            }
            "identifier" => push_node(sibling),
            _ => break,
        }
        next = sibling.next_named_sibling();
    }
}

fn split_lean_module_token(module_token: &str) -> Option<Vec<String>> {
    let segments = module_token
        .trim_start_matches('.')
        .split('.')
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    (!segments.is_empty()).then_some(segments)
}

fn has_lake_manifest(dir: &Path, index: &BTreeMap<PathBuf, String>) -> bool {
    let lakefile_lean = normalize_lookup_path(&dir.join("lakefile.lean"));
    index.contains_key(&lakefile_lean)
        || lakefile_lean.is_file()
        || dir.join("lakefile.toml").is_file()
}

fn lean_search_roots(
    source_path: &Path,
    root: &Path,
    index: &BTreeMap<PathBuf, String>,
) -> Vec<PathBuf> {
    let normalized_root = normalize_lookup_path(root);
    let mut roots = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push_package_root = |path: PathBuf| {
        for candidate in [path.clone(), path.join("src")] {
            let norm = normalize_lookup_path(&candidate);
            if seen.insert(norm.clone()) {
                roots.push(norm);
            }
        }
    };

    if let Some(mut dir) = source_path.parent().map(normalize_lookup_path) {
        while dir.starts_with(&normalized_root) {
            if has_lake_manifest(&dir, index) {
                push_package_root(dir.clone());
            }
            if dir == normalized_root || !dir.pop() {
                break;
            }
        }
    }
    push_package_root(normalized_root);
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

    #[test]
    fn resolves_multi_module_lean_imports_on_single_line() {
        let sources = vec![
            SourceFile::new(
                "proj/MyPkg/Main.lean",
                "import MyPkg.A MyPkg.B MyPkg.C -- trailing\nMyPkg.D\ndef main := 0\n",
            ),
            SourceFile::new("proj/MyPkg/A.lean", "def a := 1\n"),
            SourceFile::new("proj/MyPkg/B.lean", "def b := 2\n"),
            SourceFile::new("proj/MyPkg/C.lean", "def c := 3\n"),
            SourceFile::new("proj/MyPkg/D.lean", "def d := 4\n"),
        ];
        let scan = scan_dependency_graph_report(&sources, Path::new("proj"));
        assert_eq!(scan.unresolved_edges, 0);
        for target in [
            "proj/MyPkg/A.lean",
            "proj/MyPkg/B.lean",
            "proj/MyPkg/C.lean",
        ] {
            assert!(
                scan.snapshot
                    .edges
                    .iter()
                    .any(|e| e.from == "proj/MyPkg/Main.lean" && e.to == target),
                "expected Main -> {target}: {:#?}",
                scan.snapshot.edges
            );
        }
        assert!(
            scan.snapshot
                .edges
                .iter()
                .all(|e| e.to != "proj/MyPkg/D.lean"),
            "next-line command must not be treated as an import continuation: {:#?}",
            scan.snapshot.edges
        );
    }

    #[test]
    fn lean_search_roots_prefer_package_and_lake_roots_without_local_shadowing_or_hijacking() {
        let sources = vec![
            SourceFile::new("proj/Foo.lean", "def top := 1\n"),
            SourceFile::new("proj/MyPkg/Foo.lean", "def local_shadow := 2\n"),
            SourceFile::new("proj/MyPkg/Core.lean", "def core := 1\n"),
            SourceFile::new(
                "proj/MyPkg/Main.lean",
                "import Foo\nimport Core\ndef main := top\n",
            ),
            SourceFile::new("proj/packages/p/lakefile.lean", "import Lake\n"),
            SourceFile::new("proj/packages/p/Sub/A.lean", "def a := 1\n"),
            SourceFile::new("proj/packages/p/Sub/B.lean", "import Sub.A\ndef b := a\n"),
        ];
        let scan = scan_dependency_graph_report(&sources, Path::new("proj"));
        let edges: Vec<(&str, &str)> = scan
            .snapshot
            .edges
            .iter()
            .map(|e| (e.from.as_str(), e.to.as_str()))
            .collect();
        assert!(edges.contains(&("proj/MyPkg/Main.lean", "proj/Foo.lean")));
        assert!(!edges.iter().any(|(_, to)| *to == "proj/MyPkg/Foo.lean"));
        assert!(!edges.iter().any(|(_, to)| *to == "proj/MyPkg/Core.lean"));
        assert!(edges.contains(&("proj/packages/p/Sub/B.lean", "proj/packages/p/Sub/A.lean")));
    }
}
