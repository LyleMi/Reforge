use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::super::model::FlowGraph;
use super::{ImplContext, RustIndex};

pub(super) fn base_type_name(ty: &str) -> &str {
    ty.split('<').next().unwrap_or(ty)
}

struct MethodLookup<'a> {
    crate_key: &'a str,
    receiver_type: &'a str,
    method_name: &'a str,
    expected_arity: usize,
    require_public: bool,
}

#[derive(Debug, Clone)]
pub(super) struct FileModule {
    pub crate_root: PathBuf,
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
            crate_root,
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
        crate_root,
        symbol,
    }
}

pub(super) fn parse_cargo_crate_name(crate_root: &Path) -> Option<String> {
    let manifest_path = crate_root.join("Cargo.toml");
    let content = std::fs::read_to_string(manifest_path).ok()?;
    let parsed: toml::Value = toml::from_str(&content).ok()?;
    let raw_name = parsed
        .get("lib")
        .and_then(|lib| lib.get("name"))
        .and_then(toml::Value::as_str)
        .or_else(|| {
            parsed
                .get("package")
                .and_then(|pkg| pkg.get("name"))
                .and_then(toml::Value::as_str)
        })?;
    let trimmed = raw_name.trim();
    (!trimmed.is_empty()).then(|| trimmed.replace('-', "_"))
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
    if let Some(cross_crate) = resolve_workspace_function(ctx, raw) {
        return Some(cross_crate);
    }
    resolve_associated_fallback(ctx, raw, expected_arity)
}

fn resolve_workspace_function(ctx: &ResolveContext<'_>, raw: &str) -> Option<(String, usize)> {
    if raw.starts_with("crate::")
        || raw.starts_with("self::")
        || raw.starts_with("super::")
        || raw.starts_with("Self::")
    {
        return None;
    }
    let raw_candidates = collect_raw_candidates(ctx, raw);
    let mut resolved = Vec::new();
    for candidate in raw_candidates {
        let Some((crate_head, rest)) = candidate.split_once("::") else {
            continue;
        };
        let Some(target_crate_key) = ctx.rust_index.unique_workspace_crate(crate_head) else {
            continue;
        };
        let target_symbol = format!("crate::{rest}");
        if let Some((symbol, index)) =
            resolve_candidate(&target_symbol, target_crate_key, ctx.graph)
            && (target_crate_key == ctx.crate_key || ctx.graph.functions[index].public)
        {
            resolved.push((symbol, index));
        }
    }
    resolved.sort_by_key(|(_, index)| *index);
    resolved.dedup_by_key(|(_, index)| *index);
    (resolved.len() == 1).then(|| resolved[0].clone())
}

fn collect_raw_candidates(ctx: &ResolveContext<'_>, raw: &str) -> BTreeSet<String> {
    let mut candidates = BTreeSet::new();
    let stripped = raw.strip_prefix("::").unwrap_or(raw);
    let module_key = resolution_key(ctx.crate_key, ctx.module);
    let raw_imports = ctx.rust_index.raw_imports.get(&module_key);
    let raw_globs = ctx.rust_index.raw_glob_imports.get(&module_key);

    if stripped.contains("::") {
        candidates.insert(stripped.to_owned());
        if let Some((head, tail)) = stripped.split_once("::")
            && let Some(target) = raw_imports.and_then(|imports| imports.get(head))
        {
            candidates.insert(format!("{target}::{tail}"));
        }
    } else if let Some(target) = raw_imports.and_then(|imports| imports.get(stripped)) {
        candidates.insert(target.clone());
    }
    for glob_prefix in raw_globs.into_iter().flatten() {
        candidates.insert(format!("{glob_prefix}::{stripped}"));
    }
    candidates
}

pub(super) fn expand_external_call_target(ctx: &ResolveContext<'_>, raw: &str) -> String {
    let stripped = raw.strip_prefix("::").unwrap_or(raw);
    let module_key = resolution_key(ctx.crate_key, ctx.module);
    let raw_imports = ctx.rust_index.raw_imports.get(&module_key);
    if let Some((head, tail)) = stripped.split_once("::") {
        if let Some(target) = raw_imports.and_then(|imports| imports.get(head)) {
            return format!("{target}::{tail}");
        }
        return stripped.to_owned();
    }
    if let Some(target) = raw_imports.and_then(|imports| imports.get(stripped)) {
        return target.clone();
    }
    stripped.to_owned()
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
        collect_qualified_candidates(
            ctx.module,
            raw,
            module_imports,
            glob_modules,
            &mut candidates,
        );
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
        ctx.enclosing_impl
            .map(|impl_ctx| impl_ctx.short_type.as_str())?
    } else {
        type_part.rsplit("::").next()?
    };
    if let Some(local) = resolve_method_in_crate(
        ctx,
        &MethodLookup {
            crate_key: ctx.crate_key,
            receiver_type: short_type,
            method_name,
            expected_arity,
            require_public: false,
        },
    ) {
        return Some(local);
    }
    let stripped_type = type_part.strip_prefix("::").unwrap_or(type_part);
    if let Some((crate_head, _)) = stripped_type.split_once("::")
        && let Some(target_crate_key) = ctx.rust_index.unique_workspace_crate(crate_head)
    {
        return resolve_method_in_crate(
            ctx,
            &MethodLookup {
                crate_key: target_crate_key,
                receiver_type: short_type,
                method_name,
                expected_arity,
                require_public: target_crate_key != ctx.crate_key,
            },
        );
    }
    resolve_cross_crate_method(ctx, short_type, method_name, expected_arity)
}

pub(super) fn resolve_method(
    ctx: &ResolveContext<'_>,
    receiver_type: &str,
    method_name: &str,
    expected_arity: usize,
) -> Option<(String, usize)> {
    let short_type = base_type_name(receiver_type);
    if let Some(local) = resolve_method_in_crate(
        ctx,
        &MethodLookup {
            crate_key: ctx.crate_key,
            receiver_type: short_type,
            method_name,
            expected_arity,
            require_public: false,
        },
    ) {
        return Some(local);
    }
    resolve_cross_crate_method(ctx, short_type, method_name, expected_arity)
}

fn resolve_cross_crate_method(
    ctx: &ResolveContext<'_>,
    short_type: &str,
    method_name: &str,
    expected_arity: usize,
) -> Option<(String, usize)> {
    let module_key = resolution_key(ctx.crate_key, ctx.module);
    if let Some(target) = ctx
        .rust_index
        .raw_imports
        .get(&module_key)
        .and_then(|imports| imports.get(short_type))
        && let Some((crate_head, _)) = target.split_once("::")
        && let Some(target_crate_key) = ctx.rust_index.unique_workspace_crate(crate_head)
    {
        return resolve_method_in_crate(
            ctx,
            &MethodLookup {
                crate_key: target_crate_key,
                receiver_type: short_type,
                method_name,
                expected_arity,
                require_public: target_crate_key != ctx.crate_key,
            },
        );
    }

    let mut matches = Vec::new();
    for crate_keys in ctx.rust_index.workspace_crates.values() {
        for crate_key in crate_keys {
            if crate_key == ctx.crate_key {
                continue;
            }
            if let Some(found) = resolve_method_in_crate(
                ctx,
                &MethodLookup {
                    crate_key,
                    receiver_type: short_type,
                    method_name,
                    expected_arity,
                    require_public: true,
                },
            ) {
                matches.push(found);
            }
        }
    }
    matches.sort_by_key(|(_, index)| *index);
    matches.dedup_by_key(|(_, index)| *index);
    (matches.len() == 1).then(|| matches[0].clone())
}

fn resolve_method_in_crate(
    ctx: &ResolveContext<'_>,
    lookup: &MethodLookup<'_>,
) -> Option<(String, usize)> {
    let key = (
        lookup.crate_key.to_owned(),
        lookup.receiver_type.to_owned(),
        lookup.method_name.to_owned(),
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
            .filter(|&index| {
                ctx.graph.functions[index].parameter_groups.len() == lookup.expected_arity
                    && (!lookup.require_public || ctx.graph.functions[index].public)
            })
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
