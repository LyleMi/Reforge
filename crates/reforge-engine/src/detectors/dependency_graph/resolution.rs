use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use crate::detectors::similarity::SourceFile;

use super::DependencyGraph;
use super::resolution_csharp::{CSharpTypeIndex, csharp_type_index, resolve_csharp_dependencies};
use super::resolution_js_py::{
    PythonImportStatement, c_like_import_specifier, javascript_import_specifiers,
    python_import_statements, python_local_search_roots, resolve_ts_nodenext_extension,
    ruby_import_specifier,
};
use super::resolution_lean::resolve_lean_dependencies;
use super::resolution_rust::{
    RustModuleSpecifier, rust_crate_root, rust_include_specifiers, rust_module_contexts,
    rust_module_directory, rust_module_specifiers, rust_use_paths,
};

struct ResolutionContext<'a> {
    root: &'a Path,
    index: &'a BTreeMap<PathBuf, String>,
    rust_module_contexts: &'a BTreeMap<PathBuf, PathBuf>,
    csharp_types: &'a CSharpTypeIndex,
}

pub(super) fn build_dependency_graph(
    sources: &[SourceFile],
    root: &Path,
) -> (DependencyGraph, BTreeMap<String, usize>) {
    let index = source_index(sources);
    let rust_contexts = rust_module_contexts(sources, &index, normalize_index_path);
    let csharp_types = csharp_type_index(sources);
    let ctx = ResolutionContext {
        root,
        index: &index,
        rust_module_contexts: &rust_contexts,
        csharp_types: &csharp_types,
    };
    let mut graph = DependencyGraph::default();
    let mut unresolved_by_file = BTreeMap::new();

    for source in sources {
        let unresolved = add_source_dependencies(source, &ctx, &mut graph);
        if unresolved > 0 {
            unresolved_by_file.insert(source.display_path.clone(), unresolved);
        }
    }

    (graph, unresolved_by_file)
}

fn add_source_dependencies(
    source: &SourceFile,
    ctx: &ResolutionContext<'_>,
    graph: &mut DependencyGraph,
) -> usize {
    let language = Language::for_path(&source.path);
    if language == Language::Other {
        return 0;
    }
    graph.add_node(source.display_path.clone());
    match language {
        Language::Rust => add_rust_dependencies(source, ctx, graph),
        Language::CSharp => {
            for target in resolve_csharp_dependencies(source, ctx.csharp_types) {
                if target != source.display_path {
                    graph.add_edge(source.display_path.clone(), target);
                }
            }
            0
        }
        Language::Python => add_python_dependencies(source, ctx.root, ctx.index, graph),
        Language::JavaScript => add_javascript_dependencies(source, ctx.index, graph),
        Language::Lean => {
            for target in
                resolve_lean_dependencies(source, ctx.root, ctx.index, normalize_index_path)
            {
                graph.add_edge(source.display_path.clone(), target);
            }
            0
        }
        Language::Ruby | Language::CLike => {
            add_line_import_dependencies(source, ctx, language, graph)
        }
        Language::Other => 0,
    }
}

fn add_line_import_dependencies(
    source: &SourceFile,
    ctx: &ResolutionContext<'_>,
    language: Language,
    graph: &mut DependencyGraph,
) -> usize {
    let mut unresolved = 0;
    for specifier in import_specifiers(&source.source, language) {
        match resolve_import(source, ctx.root, &specifier, language, ctx.index) {
            Some(target) => graph.add_edge(source.display_path.clone(), target),
            None if is_unresolved_local_specifier(&specifier, language) => unresolved += 1,
            None => {}
        }
    }
    unresolved
}

fn add_javascript_dependencies(
    source: &SourceFile,
    index: &BTreeMap<PathBuf, String>,
    graph: &mut DependencyGraph,
) -> usize {
    let vue_source = crate::lang::vue_script_source(&source.path, &source.source);
    let dependency_source = vue_source.as_deref().unwrap_or(&source.source);
    let mut unresolved = 0;
    let Some(parent) = source.path.parent() else {
        return 0;
    };
    for specifier in javascript_import_specifiers(dependency_source) {
        match resolve_relative_import(parent, None, &specifier, Language::JavaScript, index) {
            Some(target) => graph.add_edge(source.display_path.clone(), target),
            None if is_unresolved_local_specifier(&specifier, Language::JavaScript) => {
                unresolved += 1;
            }
            None => {}
        }
    }
    unresolved
}

fn add_python_dependencies(
    source: &SourceFile,
    root: &Path,
    index: &BTreeMap<PathBuf, String>,
    graph: &mut DependencyGraph,
) -> usize {
    let Some(base_dir) = source.path.parent() else {
        return 0;
    };
    let mut unresolved = 0;
    for import in python_import_statements(&source.source) {
        let targets = resolve_python_import_statement(base_dir, root, &import, index);
        if targets.is_empty() {
            if import.dots > 0 {
                unresolved += 1;
            }
        } else {
            for target in targets {
                graph.add_edge(source.display_path.clone(), target);
            }
        }
    }
    unresolved
}

fn add_rust_dependencies(
    source: &SourceFile,
    ctx: &ResolutionContext<'_>,
    graph: &mut DependencyGraph,
) -> usize {
    let mut unresolved = 0;
    for included in rust_include_specifiers(&source.source) {
        match source.path.parent().and_then(|parent| {
            resolve_file_candidate(&parent.join(included), Language::Rust, ctx.index)
        }) {
            Some(target) => graph.add_edge(source.display_path.clone(), target),
            None => unresolved += 1,
        }
    }
    for module in rust_module_specifiers(&source.source) {
        let target = match module {
            RustModuleSpecifier::Standard(module) => {
                resolve_rust_module(source, &module, ctx.index, ctx.rust_module_contexts)
            }
            RustModuleSpecifier::PathOverride(_, path) => source.path.parent().and_then(|parent| {
                resolve_file_candidate(&parent.join(path), Language::Rust, ctx.index)
            }),
        };
        match target {
            Some(target) => graph.add_edge(source.display_path.clone(), target),
            None => unresolved += 1,
        }
    }

    let crate_root = rust_crate_root(&source.path, ctx.index, ctx.root, normalize_index_path);
    let normalized = normalize_index_path(&source.path);
    let module_dir = ctx
        .rust_module_contexts
        .get(&normalized)
        .cloned()
        .unwrap_or_else(|| rust_module_directory(&source.path));

    for (inline_mod_depth, segments) in rust_use_paths(&source.source) {
        if let Some(target) = resolve_rust_use_path(
            &segments,
            inline_mod_depth,
            &crate_root,
            &module_dir,
            ctx.index,
        ) {
            graph.add_edge(source.display_path.clone(), target);
        }
    }

    unresolved
}

fn resolve_rust_use_path(
    segments: &[String],
    inline_mod_depth: usize,
    crate_root: &Path,
    module_dir: &Path,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    match segments.first()?.as_str() {
        "crate" => resolve_rust_prefix(crate_root, &segments[1..], index),
        "super" => {
            resolve_rust_super_use(segments, inline_mod_depth, crate_root, module_dir, index)
        }
        "self" if inline_mod_depth == 0 => resolve_rust_prefix(module_dir, &segments[1..], index),
        _ => None,
    }
}

fn resolve_rust_prefix(
    base_dir: &Path,
    rest: &[String],
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    if rest.is_empty() {
        return None;
    }
    resolve_module_path(
        base_dir,
        rest.iter().map(String::as_str),
        Language::Rust,
        index,
    )
}

fn resolve_rust_super_use(
    segments: &[String],
    inline_mod_depth: usize,
    crate_root: &Path,
    module_dir: &Path,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let super_count = segments.iter().take_while(|seg| *seg == "super").count();
    if super_count < inline_mod_depth {
        return None;
    }
    let effective_supers = super_count - inline_mod_depth;
    let mut base = normalize_index_path(module_dir);
    let normalized_crate_root = normalize_index_path(crate_root);
    for _ in 0..effective_supers {
        if base == normalized_crate_root || !base.pop() {
            return None;
        }
    }
    resolve_rust_prefix(&base, &segments[super_count..], index)
}

fn is_unresolved_local_specifier(specifier: &str, language: Language) -> bool {
    is_local_specifier(specifier, language)
        && Path::new(specifier)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_none_or(|extension| language_extensions(language).contains(&extension))
}

fn is_local_specifier(specifier: &str, language: Language) -> bool {
    match language {
        Language::JavaScript | Language::Python => specifier.starts_with('.'),
        Language::Ruby | Language::Rust | Language::CLike => true,
        Language::CSharp | Language::Lean | Language::Other => false,
    }
}

fn source_index(sources: &[SourceFile]) -> BTreeMap<PathBuf, String> {
    sources
        .iter()
        .map(|source| {
            (
                normalize_index_path(&source.path),
                source.display_path.clone(),
            )
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Language {
    Rust,
    JavaScript,
    Python,
    Ruby,
    CLike,
    CSharp,
    Lean,
    Other,
}

impl Language {
    fn for_path(path: &Path) -> Self {
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("rs") => Self::Rust,
            Some("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "vue") => {
                Self::JavaScript
            }
            Some("py") => Self::Python,
            Some("rb") => Self::Ruby,
            Some("c" | "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx") => Self::CLike,
            Some("cs" | "csx") => Self::CSharp,
            Some("lean") => Self::Lean,
            _ => Self::Other,
        }
    }
}

fn import_specifiers(source: &str, language: Language) -> Vec<String> {
    source
        .lines()
        .filter_map(|line| import_specifier_from_line(line, language))
        .collect()
}

fn import_specifier_from_line(line: &str, language: Language) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || (language != Language::CLike && trimmed.starts_with('#'))
    {
        return None;
    }

    match language {
        Language::Ruby => ruby_import_specifier(trimmed),
        Language::CLike => c_like_import_specifier(trimmed),
        _ => None,
    }
}

fn resolve_python_import_statement(
    base_dir: &Path,
    root: &Path,
    import: &PythonImportStatement,
    index: &BTreeMap<PathBuf, String>,
) -> Vec<String> {
    let mut resolved = BTreeSet::new();
    let candidate_roots = if import.dots > 0 {
        let mut dir = normalize_index_path(base_dir);
        for _ in 1..import.dots {
            dir.pop();
        }
        vec![dir]
    } else {
        python_local_search_roots(base_dir, root, index, normalize_index_path)
    };

    for search_root in candidate_roots {
        resolve_python_in_root(&search_root, import, index, &mut resolved);
        if !resolved.is_empty() {
            break;
        }
    }

    resolved.into_iter().collect()
}

fn resolve_python_in_root(
    search_root: &Path,
    import: &PythonImportStatement,
    index: &BTreeMap<PathBuf, String>,
    resolved: &mut BTreeSet<String>,
) {
    if import.module.is_empty() {
        let mut found_named = false;
        for name in &import.names {
            if let Some(target) =
                resolve_file_candidate(&search_root.join(name), Language::Python, index)
            {
                resolved.insert(target);
                found_named = true;
            }
        }
        if !found_named && let Some(init) = indexed_path(&search_root.join("__init__.py"), index) {
            resolved.insert(init);
        }
        return;
    }

    let mut found_any = false;
    for name in &import.names {
        let mut combined: Vec<&str> = import.module.iter().map(String::as_str).collect();
        combined.push(name.as_str());
        if let Some(target) =
            resolve_module_path(search_root, combined.into_iter(), Language::Python, index)
        {
            resolved.insert(target);
            found_any = true;
        }
    }
    if !found_any
        && let Some(target) = resolve_module_path(
            search_root,
            import.module.iter().map(String::as_str),
            Language::Python,
            index,
        )
    {
        resolved.insert(target);
    }
}

fn identifier_like(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn resolve_import(
    source: &SourceFile,
    root: &Path,
    specifier: &str,
    language: Language,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    match language {
        Language::JavaScript | Language::Ruby | Language::CLike => resolve_relative_import(
            source.path.parent()?,
            Some(root),
            specifier,
            language,
            index,
        ),
        _ => None,
    }
}

fn resolve_rust_module(
    source: &SourceFile,
    module: &str,
    index: &BTreeMap<PathBuf, String>,
    module_contexts: &BTreeMap<PathBuf, PathBuf>,
) -> Option<String> {
    let normalized = normalize_index_path(&source.path);
    let module_directory = module_contexts
        .get(&normalized)
        .cloned()
        .unwrap_or_else(|| rust_module_directory(&source.path));
    resolve_file_candidate(&module_directory.join(module), Language::Rust, index)
}

fn resolve_module_path<'a>(
    root: &Path,
    segments: impl Iterator<Item = &'a str>,
    language: Language,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let segments = segments
        .filter(|segment| identifier_like(segment))
        .collect::<Vec<_>>();

    for end in (1..=segments.len()).rev() {
        let candidate = segments[..end]
            .iter()
            .fold(root.to_path_buf(), |path, segment| path.join(segment));
        if let Some(target) = resolve_file_candidate(&candidate, language, index) {
            return Some(target);
        }
    }

    None
}

fn resolve_relative_import(
    base_dir: &Path,
    root: Option<&Path>,
    specifier: &str,
    language: Language,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    if !specifier.starts_with('.') && !matches!(language, Language::CLike | Language::Ruby) {
        return None;
    }

    let candidate = normalize_index_path(&base_dir.join(specifier));
    if let Some(found) = resolve_file_candidate(&candidate, language, index) {
        return Some(found);
    }

    if language == Language::CLike
        && !specifier.starts_with('.')
        && let Some(workspace_root) = root
    {
        for base in [workspace_root.to_path_buf(), workspace_root.join("include")] {
            if let Some(found) = resolve_file_candidate(&base.join(specifier), language, index) {
                return Some(found);
            }
        }
    }

    None
}

fn resolve_file_candidate(
    candidate: &Path,
    language: Language,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let candidate = normalize_index_path(candidate);
    if let Some(found) = indexed_path(&candidate, index) {
        return Some(found);
    }
    if language == Language::JavaScript
        && let Some(found) = resolve_ts_nodenext_extension(&candidate, index, normalize_index_path)
    {
        return Some(found);
    }
    if candidate
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| language_extensions(language).contains(&ext))
    {
        return None;
    }
    extensionless_file_candidates(&candidate, language)
        .into_iter()
        .find_map(|path| indexed_path(&path, index))
}

fn indexed_path(candidate: &Path, index: &BTreeMap<PathBuf, String>) -> Option<String> {
    index.get(&normalize_index_path(candidate)).cloned()
}

fn extensionless_file_candidates(candidate: &Path, language: Language) -> Vec<PathBuf> {
    let extensions = language_extensions(language);
    let mut candidates = extensions
        .iter()
        .map(|extension| append_extension(candidate, extension))
        .collect::<Vec<_>>();
    match language {
        Language::Rust => candidates.push(candidate.join("mod.rs")),
        Language::Python => candidates.push(candidate.join("__init__.py")),
        _ => candidates.extend(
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

fn language_extensions(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => &["rs"],
        Language::JavaScript => &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue"],
        Language::Python => &["py"],
        Language::Ruby => &["rb"],
        Language::CLike => &["c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx"],
        Language::CSharp => &["cs", "csx"],
        Language::Lean => &["lean"],
        Language::Other => &[],
    }
}

fn normalize_index_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    normalized
}
