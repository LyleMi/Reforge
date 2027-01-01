use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::index::ParsedSourceFile;
use crate::lang::{DepGraphSpec, lean_import_modules};
use crate::pathing::normalize_lookup_path;

use super::super::DependencyGraph;
use super::{ResolutionContext, SearchRoots, resolve_file_candidate};

pub(super) fn add_lean_dependencies(
    ctx: &ResolutionContext<'_>,
    parsed: &ParsedSourceFile,
    dep_spec: DepGraphSpec,
    graph: &mut DependencyGraph,
) -> usize {
    let source = &parsed.file;
    let search_roots = lean_search_roots(&source.path, ctx.root, ctx.index);

    for segments in lean_import_modules(&parsed.tree, source.source.as_ref()) {
        for base in &search_roots {
            let mut candidate = base.clone();
            for segment in &segments {
                candidate.push(segment);
            }
            if let Some(target) = resolve_file_candidate(&candidate, dep_spec, ctx.index) {
                graph.add_edge(source.display_path.clone(), target);
                break;
            }
        }
    }
    0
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
    let mut roots = SearchRoots::default();

    if let Some(mut dir) = source_path.parent().map(normalize_lookup_path) {
        while dir.starts_with(&normalized_root) {
            if has_lake_manifest(&dir, index) {
                roots.push_with_src(dir.clone());
            }
            if dir == normalized_root || !dir.pop() {
                break;
            }
        }
    }
    roots.push_with_src(normalized_root);
    roots.into_vec()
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
