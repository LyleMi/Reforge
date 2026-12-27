use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::super::model::FlowGraph;
use super::{ImplContext, RustIndex};

#[derive(Debug, Clone)]
pub(super) struct FileModule {
    pub crate_key: String,
    pub symbol: String,
}

pub(super) struct ResolveContext<'a> {
    pub crate_key: &'a str,
    pub module: &'a str,
    pub enclosing_impl: Option<&'a ImplContext>,
    pub graph: &'a FlowGraph,
    pub rust_index: &'a RustIndex,
}

pub(super) fn file_module(root: &Path, path: &Path) -> FileModule {
    let crate_root = nearest_cargo_root(root, path).unwrap_or_else(|| root.to_path_buf());
    let relative = path.strip_prefix(&crate_root).unwrap_or(path);
    let mut parts = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(value) => value.to_str().map(ToString::to_string),
            _ => None,
        })
        .collect::<Vec<_>>();
    if parts.first().is_some_and(|part| part == "src") {
        parts.remove(0);
    }
    let Some(file) = parts.pop() else {
        return FileModule {
            crate_key: crate_key(root, &crate_root),
            symbol: "crate".into(),
        };
    };
    let stem = file.strip_suffix(".rs").unwrap_or(&file);
    if !matches!(stem, "lib" | "main" | "mod") {
        parts.push(stem.to_string());
    }
    let symbol = if parts.is_empty() {
        "crate".into()
    } else {
        format!("crate::{}", parts.join("::"))
    };
    FileModule {
        crate_key: crate_key(root, &crate_root),
        symbol,
    }
}

pub(super) fn resolve_function(
    ctx: &ResolveContext<'_>,
    raw: &str,
    expected_arity: usize,
) -> Option<(String, usize)> {
    let candidates = collect_function_candidates(ctx, raw);
    let mut resolved = candidates
        .into_iter()
        .filter_map(|candidate| resolve_candidate(&candidate, ctx.crate_key, ctx.graph))
        .collect::<Vec<_>>();
    resolved.sort_by_key(|(_, index)| *index);
    resolved.dedup_by_key(|(_, index)| *index);
    if resolved.len() == 1 {
        return Some(resolved[0].clone());
    }
    if resolved.len() > 1 {
        return None;
    }
    resolve_associated_fallback(ctx, raw, expected_arity)
}

fn collect_function_candidates(ctx: &ResolveContext<'_>, raw: &str) -> BTreeSet<String> {
    let mut candidates = BTreeSet::new();
    let module_key = resolution_key(ctx.crate_key, ctx.module);
    let module_imports = ctx.graph.imports.get(&module_key);
    let glob_modules = ctx.rust_index.glob_imports.get(&module_key);

    if let Some(rest) = raw.strip_prefix("Self::") {
        if let Some(impl_ctx) = ctx.enclosing_impl {
            candidates.insert(format!("{}::{rest}", impl_ctx.prefix));
        }
        return candidates;
    }
    if raw.contains("::") {
        collect_qualified_candidates(ctx.module, raw, module_imports, glob_modules, &mut candidates);
        return candidates;
    }
    candidates.insert(format!("{}::{raw}", ctx.module));
    if let Some(target) = module_imports.and_then(|imports| imports.get(raw)) {
        candidates.insert(target.clone());
    }
    for glob_module in glob_modules.into_iter().flatten() {
        candidates.insert(format!("{glob_module}::{raw}"));
    }
    candidates
}

fn collect_qualified_candidates(
    module: &str,
    raw: &str,
    module_imports: Option<&std::collections::BTreeMap<String, String>>,
    glob_modules: Option<&Vec<String>>,
    candidates: &mut BTreeSet<String>,
) {
    candidates.insert(canonical_path(raw, module));
    if raw.starts_with("crate::") || raw.starts_with("self::") || raw.starts_with("super::") {
        return;
    }
    candidates.insert(format!("crate::{raw}"));
    if let Some((head, tail)) = raw.split_once("::")
        && let Some(target) = module_imports.and_then(|imports| imports.get(head))
    {
        candidates.insert(format!("{target}::{tail}"));
    }
    for glob_module in glob_modules.into_iter().flatten() {
        candidates.insert(format!("{glob_module}::{raw}"));
    }
}

fn resolve_associated_fallback(
    ctx: &ResolveContext<'_>,
    raw: &str,
    expected_arity: usize,
) -> Option<(String, usize)> {
    let (type_part, method_name) = raw.rsplit_once("::")?;
    let short_type = if type_part == "Self" {
        ctx.enclosing_impl.map(|impl_ctx| impl_ctx.short_type.as_str())?
    } else {
        type_part.rsplit("::").next()?
    };
    resolve_method(ctx, short_type, method_name, expected_arity)
}

pub(super) fn resolve_method(
    ctx: &ResolveContext<'_>,
    receiver_type: &str,
    method_name: &str,
    expected_arity: usize,
) -> Option<(String, usize)> {
    let key = (
        ctx.crate_key.to_owned(),
        receiver_type.to_owned(),
        method_name.to_owned(),
    );
    for table in [
        &ctx.rust_index.inherent_methods_by_type,
        &ctx.rust_index.trait_methods_by_type,
    ] {
        let Some(indices) = table.get(&key) else {
            continue;
        };
        let matching = indices
            .iter()
            .copied()
            .filter(|&index| ctx.graph.functions[index].parameter_groups.len() == expected_arity)
            .collect::<Vec<_>>();
        if matching.len() == 1 {
            let index = matching[0];
            return Some((ctx.graph.functions[index].symbol.clone(), index));
        }
        if matching.len() > 1 {
            return None;
        }
    }
    None
}

const MAX_IMPORT_EXPANSION_STEPS: usize = 16;

fn resolve_candidate(
    candidate: &str,
    crate_key: &str,
    graph: &FlowGraph,
) -> Option<(String, usize)> {
    let mut current = candidate.to_string();
    let mut seen = BTreeSet::new();
    let mut used_imports = BTreeSet::new();
    for _ in 0..=MAX_IMPORT_EXPANSION_STEPS {
        if !seen.insert(current.clone()) {
            return None;
        }
        if let Some(indices) = graph
            .functions_by_symbol
            .get(&resolution_key(crate_key, &current))
        {
            return (indices.len() == 1).then_some((current, indices[0]));
        }
        let (next, edge) = expand_import_step(&current, crate_key, graph, &used_imports)?;
        used_imports.insert(edge);
        current = next;
    }
    None
}

fn expand_import_step(
    current: &str,
    crate_key: &str,
    graph: &FlowGraph,
    used_imports: &BTreeSet<(String, String)>,
) -> Option<(String, (String, String))> {
    let mut search_end = current.len();
    while let Some(pos) = current[..search_end].rfind("::") {
        let module = &current[..pos];
        let remainder = &current[pos + 2..];
        let (segment, suffix) = match remainder.split_once("::") {
            Some((segment, suffix)) => (segment, Some(suffix)),
            None => (remainder, None),
        };
        let edge = (module.to_owned(), segment.to_owned());
        if !used_imports.contains(&edge)
            && let Some(target) = graph
                .imports
                .get(&resolution_key(crate_key, module))
                .and_then(|imports| imports.get(segment))
        {
            let expanded = match suffix {
                Some(suffix) => format!("{target}::{suffix}"),
                None => target.clone(),
            };
            return Some((expanded, edge));
        }
        search_end = pos;
    }
    None
}

pub(super) fn canonical_path(raw: &str, module: &str) -> String {
    let raw = raw.strip_prefix("::").unwrap_or(raw);
    if raw == "crate" || raw.starts_with("crate::") {
        return raw.to_string();
    }
    if raw == "self" {
        return module.to_string();
    }
    if let Some(rest) = raw.strip_prefix("self::") {
        return format!("{module}::{rest}");
    }
    if raw == "super" || raw.starts_with("super::") {
        return canonical_super_path(raw, module);
    }
    format!("{module}::{raw}")
}

fn canonical_super_path(raw: &str, module: &str) -> String {
    let mut base = module.to_string();
    let mut rest = raw;
    while rest == "super" || rest.starts_with("super::") {
        if let Some((parent, _)) = base.rsplit_once("::") {
            base = parent.to_string();
        }
        rest = rest.strip_prefix("super").unwrap_or(rest);
        rest = rest.strip_prefix("::").unwrap_or(rest);
        if rest.is_empty() {
            break;
        }
    }
    if rest.is_empty() {
        base
    } else {
        format!("{base}::{rest}")
    }
}

pub(super) fn stable_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

pub(super) fn resolution_key(crate_key: &str, symbol: &str) -> String {
    format!("{crate_key}\0{symbol}")
}

fn nearest_cargo_root(root: &Path, path: &Path) -> Option<PathBuf> {
    let boundary = if root.is_file() { root.parent()? } else { root };
    let mut current = path.parent()?;
    loop {
        if current.join("Cargo.toml").is_file() {
            return Some(current.to_path_buf());
        }
        if current == boundary || !current.starts_with(boundary) {
            return None;
        }
        current = current.parent()?;
    }
}

fn crate_key(root: &Path, crate_root: &Path) -> String {
    let relative = stable_path(root, crate_root);
    if relative.is_empty() {
        ".".into()
    } else {
        relative
    }
}
