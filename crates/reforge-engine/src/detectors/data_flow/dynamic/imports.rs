use std::path::Component;

use super::*;

pub(super) fn static_imports(
    root: &Path,
    file: &ParsedSourceFile,
) -> BTreeMap<String, ImportTarget> {
    let module = stable_path(root, &file.file.path);
    let parent = Path::new(&module).parent().unwrap_or_else(|| Path::new(""));
    let mut imports = BTreeMap::new();
    for line in file.file.source.lines().map(str::trim) {
        if let Some((names, hint)) =
            javascript_import(parent, line).or_else(|| python_import(parent, line))
        {
            extend_imports(&mut imports, names, hint);
        }
    }
    imports
}

fn javascript_import<'a>(parent: &Path, line: &'a str) -> Option<(&'a str, String)> {
    let (names, module_name) = line.strip_prefix("import {")?.split_once("} from ")?;
    Some((names, normalize_module_hint(parent, module_name)))
}

fn python_import<'a>(parent: &Path, line: &'a str) -> Option<(&'a str, String)> {
    let (module_name, names) = line.strip_prefix("from ")?.split_once(" import ")?;
    Some((
        names,
        normalize_python_module_hint(parent, module_name.trim()),
    ))
}

fn extend_imports(imports: &mut BTreeMap<String, ImportTarget>, names: &str, module_hint: String) {
    let names = names.trim().trim_start_matches('(').trim_end_matches(')');
    for name in names
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        let (exported, local) = name
            .split_once(" as ")
            .map_or((name, name), |(exported, local)| {
                (exported.trim(), local.trim())
            });
        imports.insert(
            local.into(),
            ImportTarget {
                exported_name: exported.into(),
                module_hint: module_hint.clone(),
            },
        );
    }
}

fn normalize_module_hint(parent: &Path, raw: &str) -> String {
    let raw = raw
        .trim()
        .trim_end_matches(';')
        .trim_matches(|character| character == '\'' || character == '"');
    if raw.starts_with('.') {
        normalize_relative_path(&parent.join(raw))
    } else {
        normalize_relative_path(Path::new(raw))
    }
}

fn normalize_python_module_hint(parent: &Path, raw: &str) -> String {
    let dots = raw.bytes().take_while(|&byte| byte == b'.').count();
    if dots > 0 {
        let rest = &raw[dots..];
        let mut base = parent.to_path_buf();
        for _ in 1..dots {
            if !base.pop() {
                break;
            }
        }
        for segment in rest.split('.').filter(|segment| !segment.is_empty()) {
            base.push(segment);
        }
        normalize_relative_path(&base)
    } else {
        normalize_relative_path(&PathBuf::from(raw.replace('.', "/")))
    }
}

fn normalize_relative_path(path: &Path) -> String {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::RootDir | Component::Prefix(_) => {}
        }
    }
    parts.join("/")
}

pub(super) fn module_matches(module: &str, hint: &str) -> bool {
    fn canonical_module(value: &str) -> &str {
        let stripped = value
            .strip_suffix(".js")
            .or_else(|| value.strip_suffix(".mjs"))
            .or_else(|| value.strip_suffix(".cjs"))
            .or_else(|| value.strip_suffix(".ts"))
            .or_else(|| value.strip_suffix(".mts"))
            .or_else(|| value.strip_suffix(".cts"))
            .or_else(|| value.strip_suffix(".tsx"))
            .or_else(|| value.strip_suffix(".jsx"))
            .or_else(|| value.strip_suffix(".py"))
            .unwrap_or(value);
        stripped
            .strip_suffix("/__init__")
            .or_else(|| stripped.strip_suffix("/index"))
            .unwrap_or(stripped)
    }
    let module = canonical_module(module);
    let hint = canonical_module(hint);
    !hint.is_empty() && (module == hint || module.ends_with(&format!("/{hint}")))
}
