use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::index::ParsedSourceFile;
use crate::lang::{
    DepGraphSpec, PythonImportStatement, javascript_import_specifiers, python_import_statements,
};
use crate::pathing::{normalize_lookup_path, walk_up_within_root};

use super::super::DependencyGraph;
use super::{
    ResolutionContext, SearchRoots, indexed_path, resolve_directory_index, resolve_file_candidate,
    resolve_module_path,
};

const NON_CODE_ASSET_EXTENSIONS: &[&str] = &[
    "css", "scss", "sass", "less", "styl", "pcss", "svg", "png", "jpg", "jpeg", "gif", "webp",
    "avif", "ico", "bmp", "tiff", "woff", "woff2", "ttf", "otf", "eot", "json", "jsonc", "json5",
    "yaml", "yml", "toml", "xml", "csv", "txt", "md", "mdx", "html", "htm", "wasm", "mp3", "mp4",
    "webm", "ogg", "wav", "pdf", "glsl", "wgsl", "vert", "frag", "graphql", "gql",
];

pub(super) fn add_javascript_dependencies(
    ctx: &ResolutionContext<'_>,
    parsed: &ParsedSourceFile,
    dep_spec: DepGraphSpec,
    graph: &mut DependencyGraph,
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
            resolve_directory_index(&candidate, dep_spec, ctx.index)
                .or_else(|| resolve_file_candidate(&candidate, dep_spec, ctx.index))
        } else {
            resolve_file_candidate(&candidate, dep_spec, ctx.index)
        };
        match resolved {
            Some(target) => graph.add_edge(parsed.file.display_path.clone(), target),
            None if is_unresolved_specifier(clean, dep_spec) => unresolved += 1,
            None => {}
        }
    }
    unresolved
}

pub(super) fn add_python_dependencies(
    ctx: &ResolutionContext<'_>,
    parsed: &ParsedSourceFile,
    dep_spec: DepGraphSpec,
    graph: &mut DependencyGraph,
) -> usize {
    let Some(base_dir) = parsed.file.path.parent() else {
        return 0;
    };
    let mut unresolved = 0;
    for import in python_import_statements(&parsed.tree, parsed.file.source.as_ref()) {
        let targets =
            resolve_python_import_statement(base_dir, ctx.root, &import, dep_spec, ctx.index);
        if targets.is_empty() {
            if import.dots > 0 {
                unresolved += 1;
            }
        } else {
            for target in targets {
                graph.add_edge(parsed.file.display_path.clone(), target);
            }
        }
    }
    unresolved
}

fn is_unresolved_specifier(specifier: &str, dep_spec: DepGraphSpec) -> bool {
    let Some(ext) = Path::new(specifier)
        .extension()
        .and_then(|extension| extension.to_str())
    else {
        return true;
    };
    if dep_spec.matches_extension(ext) {
        return true;
    }
    !NON_CODE_ASSET_EXTENSIONS
        .iter()
        .any(|asset| asset.eq_ignore_ascii_case(ext))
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
        let Some(dir) = walk_up_within_root(base_dir, root, import.dots - 1) else {
            return Vec::new();
        };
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
            if let Some(target) = resolve_file_candidate(&search_root.join(name), dep_spec, index) {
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

fn python_local_search_roots(
    base_dir: &Path,
    root: &Path,
    index: &BTreeMap<PathBuf, String>,
) -> Vec<PathBuf> {
    let mut roots = SearchRoots::default();
    let normalized_base = normalize_lookup_path(base_dir);
    let base_is_package = index.contains_key(&normalized_base.join("__init__.py"));
    let mut dir = normalized_base.clone();
    let mut outermost_pkg_root = None;
    while index.contains_key(&dir.join("__init__.py")) {
        if let Some(parent) = dir.parent() {
            let parent_buf = parent.to_path_buf();
            outermost_pkg_root = Some(parent_buf.clone());
            dir = parent_buf;
        } else {
            break;
        }
    }
    if let Some(pkg_root) = outermost_pkg_root {
        roots.push(pkg_root);
    }
    roots.push_with_src(root.to_path_buf());
    if !base_is_package {
        roots.push(normalized_base);
    }
    roots.into_vec()
}

pub(super) fn resolve_ts_nodenext_extension(
    candidate: &Path,
    index: &BTreeMap<PathBuf, String>,
) -> Option<String> {
    let ext = candidate.extension().and_then(|ext| ext.to_str())?;
    let fallbacks: &[&str] = match ext {
        "js" => &["ts", "tsx"],
        "jsx" => &["tsx", "ts"],
        "mjs" => &["mts"],
        "cjs" => &["cts"],
        _ => return None,
    };
    fallbacks.iter().find_map(|fallback_ext| {
        index
            .get(&normalize_lookup_path(
                &candidate.with_extension(fallback_ext),
            ))
            .cloned()
    })
}
