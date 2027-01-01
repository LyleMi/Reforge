use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::index::{ParsedSourceFile, SourceFile};
use crate::lang::{DepGraphSpec, LanguageCapability, LanguageFamily};
use crate::pathing::normalize_lookup_path;

mod csharp;
mod js_py;
mod lean;
mod rust;

use super::DependencyGraph;
use csharp::{CSharpTypeIndex, csharp_type_index, resolve_csharp_dependencies};
use js_py::{
    PythonImportStatement, identifier_like, javascript_import_specifiers, python_import_statements,
    python_local_search_roots, resolve_ts_nodenext_extension,
};
use lean::resolve_lean_dependencies;
use rust::{
    InlineModSegment, RustFileDependencies, RustModuleSpecifier, collect_rust_file_dependencies,
    resolve_rust_inline_mod_dir, rust_crate_root, rust_module_contexts, rust_module_directory,
};

const NON_CODE_ASSET_EXTENSIONS: &[&str] = &[
    "css", "scss", "sass", "less", "styl", "pcss", "svg", "png", "jpg", "jpeg", "gif", "webp",
    "avif", "ico", "bmp", "tiff", "woff", "woff2", "ttf", "otf", "eot", "json", "jsonc", "json5",
    "yaml", "yml", "toml", "xml", "csv", "txt", "md", "mdx", "html", "htm", "wasm", "mp3", "mp4",
    "webm", "ogg", "wav", "pdf", "glsl", "wgsl", "vert", "frag", "graphql", "gql",
];

struct DependencyResolver<'a> {
    root: &'a Path,
    index: &'a BTreeMap<PathBuf, String>,
    rust_deps: &'a BTreeMap<&'a str, RustFileDependencies>,
    rust_module_contexts: &'a BTreeMap<PathBuf, PathBuf>,
    csharp_types: &'a CSharpTypeIndex,
    graph: DependencyGraph,
}

pub(super) fn build_dependency_graph(
    sources: &[SourceFile],
    parsed_by_path: &BTreeMap<&str, &ParsedSourceFile>,
    root: &Path,
) -> (DependencyGraph, BTreeMap<String, usize>) {
    let index = source_index(sources);
    let extra_parsed = parse_missing_sources(sources, parsed_by_path);
    let all_parsed = collect_all_parsed(sources, parsed_by_path, &extra_parsed);
    let rust_deps = collect_rust_file_dependencies(&all_parsed);
    let rust_contexts = rust_module_contexts(&all_parsed, &rust_deps, &index);
    let csharp_types = csharp_type_index(&all_parsed);
    let resolver = DependencyResolver {
        root,
        index: &index,
        rust_deps: &rust_deps,
        rust_module_contexts: &rust_contexts,
        csharp_types: &csharp_types,
        graph: DependencyGraph::default(),
    };
    resolver.build(sources, &all_parsed)
}

fn parse_missing_sources(
    sources: &[SourceFile],
    parsed_by_path: &BTreeMap<&str, &ParsedSourceFile>,
) -> Vec<ParsedSourceFile> {
    sources
        .iter()
        .filter(|source| {
            !parsed_by_path.contains_key(source.display_path.as_str())
                && crate::lang::spec_for_path(&source.path)
                    .is_some_and(|spec| spec.capabilities.contains(LanguageCapability::DepGraph))
        })
        .filter_map(|source| crate::index::parse_source_file_lenient(source.clone()))
        .collect()
}

fn collect_all_parsed<'a>(
    sources: &'a [SourceFile],
    parsed_by_path: &BTreeMap<&'a str, &'a ParsedSourceFile>,
    extra: &'a [ParsedSourceFile],
) -> BTreeMap<&'a str, &'a ParsedSourceFile> {
    let mut map = BTreeMap::new();
    for source in sources {
        if let Some(&parsed) = parsed_by_path.get(source.display_path.as_str()) {
            map.insert(source.display_path.as_str(), parsed);
        }
    }
    for parsed in extra {
        map.entry(parsed.file.display_path.as_str())
            .or_insert(parsed);
    }
    map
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
            LanguageFamily::Rust => self.add_rust_dependencies(parsed, dep_spec),
            LanguageFamily::CSharp => {
                for target in resolve_csharp_dependencies(parsed, self.csharp_types) {
                    if target != source.display_path {
                        self.graph.add_edge(source.display_path.clone(), target);
                    }
                }
                0
            }
            LanguageFamily::Python => self.add_python_dependencies(parsed, dep_spec),
            LanguageFamily::JavaScriptTypeScript => {
                self.add_javascript_dependencies(parsed, dep_spec)
            }
            LanguageFamily::Lean => {
                for target in resolve_lean_dependencies(parsed, self.root, self.index) {
                    self.graph.add_edge(source.display_path.clone(), target);
                }
                0
            }
            _ => 0,
        }
    }

    fn add_javascript_dependencies(
        &mut self,
        parsed: &ParsedSourceFile,
        dep_spec: DepGraphSpec,
    ) -> usize {
        let Some(parent) = parsed.file.path.parent() else {
            return 0;
        };
        let mut unresolved = 0;
        for specifier in javascript_import_specifiers(&parsed.tree, parsed.file.source.as_ref()) {
            if !specifier.starts_with('.') {
                continue;
            }
            let clean = specifier
                .split_once(['?', '#'])
                .map_or(specifier.as_str(), |(path, _)| path);
            if clean.is_empty() {
                continue;
            }
            let candidate = normalize_lookup_path(&parent.join(clean));
            let is_dir_specifier = clean == "."
                || clean == ".."
                || clean.ends_with('/')
                || clean.ends_with("/.")
                || clean.ends_with("/..");
            let resolved = if is_dir_specifier {
                resolve_directory_index(&candidate, Some(dep_spec), dep_spec.extensions, self.index)
                    .or_else(|| {
                        resolve_file_candidate(
                            &candidate,
                            Some(dep_spec),
                            dep_spec.extensions,
                            self.index,
                        )
                    })
            } else {
                resolve_file_candidate(&candidate, Some(dep_spec), dep_spec.extensions, self.index)
            };
            match resolved {
                Some(target) => self
                    .graph
                    .add_edge(parsed.file.display_path.clone(), target),
                None if is_unresolved_specifier(clean, dep_spec.extensions) => unresolved += 1,
                None => {}
            }
        }
        unresolved
    }

    fn add_python_dependencies(
        &mut self,
        parsed: &ParsedSourceFile,
        dep_spec: DepGraphSpec,
    ) -> usize {
        let Some(base_dir) = parsed.file.path.parent() else {
            return 0;
        };
        let mut unresolved = 0;
        for import in python_import_statements(&parsed.tree, parsed.file.source.as_ref()) {
            let targets =
                resolve_python_import_statement(base_dir, self.root, &import, dep_spec, self.index);
            if targets.is_empty() {
                if import.dots > 0 {
                    unresolved += 1;
                }
            } else {
                for target in targets {
                    self.graph
                        .add_edge(parsed.file.display_path.clone(), target);
                }
            }
        }
        unresolved
    }

    fn add_rust_dependencies(
        &mut self,
        parsed: &ParsedSourceFile,
        dep_spec: DepGraphSpec,
    ) -> usize {
        let source = &parsed.file;
        let Some(deps) = self.rust_deps.get(source.display_path.as_str()) else {
            return 0;
        };
        let mut unresolved = 0;
        for included in &deps.includes {
            match source.path.parent().and_then(|parent| {
                resolve_file_candidate(
                    &parent.join(included),
                    Some(dep_spec),
                    dep_spec.extensions,
                    self.index,
                )
            }) {
                Some(target) => self.graph.add_edge(source.display_path.clone(), target),
                None => unresolved += 1,
            }
        }
        let crate_root = rust_crate_root(&source.path, self.index, self.root);
        let normalized = normalize_lookup_path(&source.path);
        let module_dir = self
            .rust_module_contexts
            .get(&normalized)
            .cloned()
            .unwrap_or_else(|| rust_module_directory(&source.path, self.index));
        let source_parent = source.path.parent().unwrap_or_else(|| Path::new(""));

        for module in &deps.modules {
            let target = match module {
                RustModuleSpecifier::Standard { inline_path, name } => {
                    let base =
                        resolve_rust_inline_mod_dir(source_parent, &module_dir, inline_path, false);
                    let mod_name = name.strip_prefix("r#").unwrap_or(name);
                    resolve_file_candidate(
                        &base.join(mod_name),
                        Some(dep_spec),
                        dep_spec.extensions,
                        self.index,
                    )
                }
                RustModuleSpecifier::PathOverride { inline_path, path } => {
                    let base =
                        resolve_rust_inline_mod_dir(source_parent, &module_dir, inline_path, true);
                    resolve_file_candidate(
                        &base.join(path),
                        Some(dep_spec),
                        dep_spec.extensions,
                        self.index,
                    )
                }
            };
            match target {
                Some(target) => self.graph.add_edge(source.display_path.clone(), target),
                None => unresolved += 1,
            }
        }

        for (inline_path, segments) in &deps.uses {
            if let Some(target) = resolve_rust_use_path(
                segments,
                inline_path,
                source_parent,
                &crate_root,
                &module_dir,
                dep_spec,
                self.index,
            ) {
                self.graph.add_edge(source.display_path.clone(), target);
            }
        }

        unresolved
    }
}

fn resolve_rust_use_path(
    segments: &[String],
    inline_path: &[InlineModSegment],
    source_parent: &Path,
    crate_root: &Path,
    module_dir: &Path,
    dep_spec: DepGraphSpec,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    match segments.first()?.as_str() {
        "crate" => resolve_rust_prefix(crate_root, &segments[1..], dep_spec, index),
        "super" => resolve_rust_super_use(
            segments,
            inline_path,
            source_parent,
            crate_root,
            module_dir,
            dep_spec,
            index,
        ),
        "self" => {
            let current_dir =
                resolve_rust_inline_mod_dir(source_parent, module_dir, inline_path, false);
            resolve_rust_prefix(&current_dir, &segments[1..], dep_spec, index)
        }
        _ => None,
    }
}

fn resolve_rust_prefix(
    base_dir: &Path,
    rest: &[String],
    dep_spec: DepGraphSpec,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    if rest.is_empty() {
        return None;
    }
    resolve_module_path(base_dir, rest.iter().map(String::as_str), dep_spec, index)
}

fn resolve_rust_super_use(
    segments: &[String],
    inline_path: &[InlineModSegment],
    source_parent: &Path,
    crate_root: &Path,
    module_dir: &Path,
    dep_spec: DepGraphSpec,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let super_count = segments.iter().take_while(|seg| *seg == "super").count();
    let base = if super_count <= inline_path.len() {
        let remaining = &inline_path[..inline_path.len() - super_count];
        resolve_rust_inline_mod_dir(source_parent, module_dir, remaining, false)
    } else {
        let effective_supers = super_count - inline_path.len();
        let mut dir = normalize_lookup_path(module_dir);
        let normalized_crate_root = normalize_lookup_path(crate_root);
        for _ in 0..effective_supers {
            if dir == normalized_crate_root || !dir.pop() {
                return None;
            }
        }
        dir
    };
    // Intentionally resolves only sibling/descendant modules under `base` and does NOT emit
    // a child->parent back-edge for `use super::*` / `use super::ParentItem`, preventing false
    // cycles on idiomatic Rust parent `mod child;` + child `use super::...` layouts.
    resolve_rust_prefix(&base, &segments[super_count..], dep_spec, index)
}

fn is_unresolved_specifier(specifier: &str, extensions: &[&str]) -> bool {
    let Some(ext) = Path::new(specifier)
        .extension()
        .and_then(|extension| extension.to_str())
    else {
        return true;
    };
    if extensions
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(ext))
    {
        return true;
    }
    !NON_CODE_ASSET_EXTENSIONS
        .iter()
        .any(|asset| asset.eq_ignore_ascii_case(ext))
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

fn resolve_python_import_statement(
    base_dir: &Path,
    root: &Path,
    import: &PythonImportStatement,
    dep_spec: DepGraphSpec,
    index: &BTreeMap<PathBuf, String>,
) -> Vec<String> {
    let mut resolved = BTreeSet::new();
    let candidate_roots = if import.dots > 0 {
        let mut dir = normalize_lookup_path(base_dir);
        let normalized_root = normalize_lookup_path(root);
        let under_root =
            !normalized_root.as_os_str().is_empty() && dir.starts_with(&normalized_root);
        for _ in 1..import.dots {
            if (under_root && dir == normalized_root) || !dir.pop() {
                return Vec::new();
            }
        }
        vec![dir]
    } else {
        python_local_search_roots(base_dir, root, index)
    };

    for search_root in candidate_roots {
        resolve_python_in_root(&search_root, import, dep_spec, index, &mut resolved);
        if !resolved.is_empty() {
            break;
        }
    }

    resolved.into_iter().collect()
}

fn resolve_python_in_root(
    search_root: &Path,
    import: &PythonImportStatement,
    dep_spec: DepGraphSpec,
    index: &BTreeMap<PathBuf, String>,
    resolved: &mut BTreeSet<String>,
) {
    if import.module.is_empty() {
        let mut unresolved_named = false;
        for name in &import.names {
            if let Some(target) = resolve_file_candidate(
                &search_root.join(name),
                Some(dep_spec),
                dep_spec.extensions,
                index,
            ) {
                resolved.insert(target);
            } else {
                unresolved_named = true;
            }
        }
        if (import.names.is_empty() || unresolved_named)
            && let Some(init) = indexed_path(&search_root.join("__init__.py"), index)
        {
            resolved.insert(init);
        }
        return;
    }

    let mut found_any = false;
    for name in &import.names {
        let mut combined: Vec<&str> = import.module.iter().map(String::as_str).collect();
        combined.push(name.as_str());
        if let Some(target) =
            resolve_module_path(search_root, combined.into_iter(), dep_spec, index)
        {
            resolved.insert(target);
            found_any = true;
        }
    }
    if !found_any
        && let Some(target) = resolve_module_path(
            search_root,
            import.module.iter().map(String::as_str),
            dep_spec,
            index,
        )
    {
        resolved.insert(target);
    }
}

fn resolve_module_path<'a>(
    root: &Path,
    segments: impl Iterator<Item = &'a str>,
    dep_spec: DepGraphSpec,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let is_rust = dep_spec.extensions == ["rs"];
    let segments = segments
        .map(|segment| {
            if is_rust {
                segment.strip_prefix("r#").unwrap_or(segment)
            } else {
                segment
            }
        })
        .take_while(|segment| identifier_like(segment))
        .collect::<Vec<_>>();

    for end in (1..=segments.len()).rev() {
        let candidate = segments[..end]
            .iter()
            .fold(root.to_path_buf(), |path, segment| path.join(segment));
        if let Some(target) =
            resolve_file_candidate(&candidate, Some(dep_spec), dep_spec.extensions, index)
        {
            return Some(target);
        }
    }

    None
}

fn resolve_file_candidate(
    candidate: &Path,
    dep_spec: Option<DepGraphSpec>,
    extensions: &[&str],
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let candidate = normalize_lookup_path(candidate);
    if let Some(found) = indexed_path(&candidate, index) {
        return Some(found);
    }
    if dep_spec.is_some_and(|spec| spec.supports_ts_nodenext)
        && let Some(found) = resolve_ts_nodenext_extension(&candidate, index)
    {
        return Some(found);
    }
    if candidate
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            extensions
                .iter()
                .any(|known| known.eq_ignore_ascii_case(ext))
        })
    {
        return None;
    }
    extensionless_file_candidates(&candidate, dep_spec, extensions)
        .into_iter()
        .find_map(|path| indexed_path(&path, index))
}

fn resolve_directory_index(
    candidate: &Path,
    dep_spec: Option<DepGraphSpec>,
    extensions: &[&str],
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let candidate = normalize_lookup_path(candidate);
    match dep_spec.and_then(|spec| spec.directory_index_file) {
        Some(index_file) => indexed_path(&candidate.join(index_file), index),
        None => extensions.iter().find_map(|extension| {
            indexed_path(&candidate.join(format!("index.{extension}")), index)
        }),
    }
}

fn indexed_path(candidate: &Path, index: &BTreeMap<PathBuf, String>) -> Option<String> {
    index.get(&normalize_lookup_path(candidate)).cloned()
}

fn extensionless_file_candidates(
    candidate: &Path,
    dep_spec: Option<DepGraphSpec>,
    extensions: &[&str],
) -> Vec<PathBuf> {
    let mut candidates = extensions
        .iter()
        .map(|extension| append_extension(candidate, extension))
        .collect::<Vec<_>>();
    match dep_spec.and_then(|spec| spec.directory_index_file) {
        Some(index_file) => candidates.push(candidate.join(index_file)),
        None => candidates.extend(
            extensions
                .iter()
                .map(|extension| candidate.join(format!("index.{extension}"))),
        ),
    }
    candidates
}

fn append_extension(path: &Path, extension: &str) -> PathBuf {
    let mut os = OsString::from(path.as_os_str());
    os.push(".");
    os.push(extension);
    PathBuf::from(os)
}
