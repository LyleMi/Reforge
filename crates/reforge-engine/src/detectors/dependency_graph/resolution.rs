use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::index::{ParsedSourceFile, ParsedSourceOverlay, SourceFile};
use crate::lang::{
    DepGraphSpec, DirectoryIndexPolicy, LanguageCapability, LanguageFamily, identifier_like,
};
use crate::pathing::normalize_lookup_path;

mod csharp;
mod js_py;
mod lean;
mod rust;

use super::DependencyGraph;
use csharp::{CSharpTypeIndex, add_csharp_dependencies, csharp_type_index};
use js_py::{add_javascript_dependencies, add_python_dependencies, resolve_ts_nodenext_extension};
use lean::add_lean_dependencies;
use rust::{RustResolutionIndex, add_rust_dependencies};

pub(super) struct ResolutionContext<'a> {
    pub(super) root: &'a Path,
    pub(super) index: &'a BTreeMap<PathBuf, String>,
}

struct DependencyResolver<'a> {
    ctx: ResolutionContext<'a>,
    rust_index: &'a RustResolutionIndex<'a>,
    csharp_types: &'a CSharpTypeIndex,
    graph: DependencyGraph,
}

pub(super) fn build_dependency_graph(
    sources: &[SourceFile],
    parsed: &[ParsedSourceFile],
    partial_parsed: &[ParsedSourceFile],
    root: &Path,
) -> (DependencyGraph, BTreeMap<String, usize>) {
    let index = source_index(sources);
    let overlay = ParsedSourceOverlay::build(
        parsed,
        partial_parsed,
        sources,
        |source| source.display_path.clone(),
        |source, _| {
            crate::lang::spec_for_path(&source.path)
                .is_some_and(|spec| spec.capabilities.contains(LanguageCapability::DepGraph))
        },
    );
    let all_parsed = overlay.as_borrowed_map();
    let rust_index = RustResolutionIndex::build(&all_parsed, &index);
    let csharp_types = csharp_type_index(&all_parsed);
    let resolver = DependencyResolver {
        ctx: ResolutionContext {
            root,
            index: &index,
        },
        rust_index: &rust_index,
        csharp_types: &csharp_types,
        graph: DependencyGraph::default(),
    };
    resolver.build(sources, &all_parsed)
}

impl DependencyResolver<'_> {
    fn build(
        mut self,
        sources: &[SourceFile],
        all_parsed: &BTreeMap<&str, &ParsedSourceFile>,
    ) -> (DependencyGraph, BTreeMap<String, usize>) {
        let mut unresolved_by_file = BTreeMap::new();

        for source in sources {
            let parsed = all_parsed.get(source.display_path.as_str()).copied();
            let unresolved = self.add_source_dependencies(source, parsed);
            if unresolved > 0 {
                unresolved_by_file.insert(source.display_path.clone(), unresolved);
            }
        }

        (self.graph, unresolved_by_file)
    }

    fn add_source_dependencies(
        &mut self,
        source: &SourceFile,
        parsed: Option<&ParsedSourceFile>,
    ) -> usize {
        let Some(parsed) = parsed else {
            return 0;
        };
        let Some(dep_spec) = parsed.family.spec().dep_graph else {
            return 0;
        };

        self.graph.add_node(source.display_path.clone());
        match parsed.family {
            LanguageFamily::Rust => add_rust_dependencies(
                &self.ctx,
                parsed,
                dep_spec,
                self.rust_index,
                &mut self.graph,
            ),
            LanguageFamily::CSharp => {
                add_csharp_dependencies(parsed, self.csharp_types, &mut self.graph)
            }
            LanguageFamily::Python => {
                add_python_dependencies(&self.ctx, parsed, dep_spec, &mut self.graph)
            }
            LanguageFamily::JavaScriptTypeScript => {
                add_javascript_dependencies(&self.ctx, parsed, dep_spec, &mut self.graph)
            }
            LanguageFamily::Lean => {
                add_lean_dependencies(&self.ctx, parsed, dep_spec, &mut self.graph)
            }
            _ => 0,
        }
    }
}

fn source_index(sources: &[SourceFile]) -> BTreeMap<PathBuf, String> {
    sources
        .iter()
        .map(|source| {
            (
                normalize_lookup_path(&source.path),
                source.display_path.clone(),
            )
        })
        .collect()
}

pub(super) fn resolve_module_path<'a>(
    root: &Path,
    segments: impl Iterator<Item = &'a str>,
    dep_spec: DepGraphSpec,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let segments = segments
        .take_while(|segment| identifier_like(segment))
        .collect::<Vec<_>>();

    for end in (1..=segments.len()).rev() {
        let candidate = segments[..end]
            .iter()
            .fold(root.to_path_buf(), |path, segment| path.join(segment));
        if let Some(target) = resolve_file_candidate(&candidate, dep_spec, index) {
            return Some(target);
        }
    }

    None
}

pub(super) fn resolve_file_candidate(
    candidate: &Path,
    dep_spec: DepGraphSpec,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let candidate = normalize_lookup_path(candidate);
    if let Some(found) = index.get(&candidate) {
        return Some(found.clone());
    }
    if dep_spec.supports_ts_nodenext
        && let Some(found) = resolve_ts_nodenext_extension(&candidate, index)
    {
        return Some(found);
    }
    if candidate
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| dep_spec.matches_extension(ext))
    {
        return None;
    }
    dep_spec
        .extensions
        .iter()
        .find_map(|extension| index.get(&append_extension(&candidate, extension)).cloned())
        .or_else(|| resolve_directory_index(&candidate, dep_spec, index))
}

pub(super) fn resolve_directory_index(
    candidate: &Path,
    dep_spec: DepGraphSpec,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let candidate = normalize_lookup_path(candidate);
    match dep_spec.directory_index {
        DirectoryIndexPolicy::None => None,
        DirectoryIndexPolicy::Named(index_file) => index.get(&candidate.join(index_file)).cloned(),
        DirectoryIndexPolicy::IndexWithExtensions => dep_spec
            .extensions
            .iter()
            .find_map(|ext| index.get(&candidate.join(format!("index.{ext}"))).cloned()),
    }
}

#[derive(Default)]
pub(super) struct SearchRoots {
    roots: Vec<PathBuf>,
    seen: BTreeSet<PathBuf>,
}

impl SearchRoots {
    pub(super) fn push(&mut self, path: PathBuf) {
        let norm = normalize_lookup_path(&path);
        if self.seen.insert(norm.clone()) {
            self.roots.push(norm);
        }
    }

    pub(super) fn push_with_src(&mut self, path: PathBuf) {
        let src = path.join("src");
        self.push(path);
        self.push(src);
    }

    pub(super) fn into_vec(self) -> Vec<PathBuf> {
        self.roots
    }
}

pub(super) fn indexed_path(candidate: &Path, index: &BTreeMap<PathBuf, String>) -> Option<String> {
    index.get(&normalize_lookup_path(candidate)).cloned()
}

pub(super) fn append_extension(path: &Path, extension: &str) -> PathBuf {
    let mut os = OsString::from(path.as_os_str());
    os.push(".");
    os.push(extension);
    PathBuf::from(os)
}
