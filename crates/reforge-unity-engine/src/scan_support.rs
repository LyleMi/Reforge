use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub(crate) struct ProjectFiles<'a> {
    pub(crate) root: &'a Path,
    pub(crate) paths: &'a [PathBuf],
    pub(crate) package_cache_paths: &'a [PathBuf],
    pub(crate) package_cache: bool,
}

pub(crate) fn is_editor_path(display_path: &str) -> bool {
    display_path
        .split('/')
        .any(|part| part.eq_ignore_ascii_case("editor"))
}

pub(crate) fn meta_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.meta", path.display()))
}

pub(crate) fn extension(path: &Path) -> Option<&str> {
    path.extension().and_then(|value| value.to_str())
}

pub(crate) fn display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

pub(crate) fn meta_guid(contents: &str) -> Option<String> {
    contents
        .lines()
        .find_map(|line| line.trim().strip_prefix("guid:").map(str::trim))
        .filter(|value| {
            value.len() == 32 && value.chars().all(|character| character.is_ascii_hexdigit())
        })
        .map(str::to_ascii_lowercase)
}

pub(crate) fn guids(line: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut remaining = line;
    while let Some((_, rest)) = remaining.split_once("guid:") {
        let trimmed = rest.trim_start();
        let len = trimmed.bytes().take_while(u8::is_ascii_hexdigit).count();
        if len == 32 {
            values.push(trimmed[..32].to_ascii_lowercase());
        }
        remaining = &trimmed[len..];
    }
    values
}

pub(crate) fn class_name(source: &str) -> Option<&str> {
    source.lines().find_map(|line| {
        let mut tokens =
            line.split(|character: char| character.is_whitespace() || matches!(character, ':' | '{'));
        tokens
            .find(|token| *token == "class")
            .and_then(|_| tokens.next())
    })
}

pub(crate) fn serialized_field_count(source: &str) -> usize {
    let mut attribute = false;
    let mut count = 0;
    for line in source.lines().map(str::trim) {
        attribute |= line.contains("[SerializeField]") || line.contains("[SerializeReference]");
        let declaration = line.ends_with(';') && !line.contains('(');
        if declaration
            && !line.contains(" static ")
            && !line.starts_with("static ")
            && (line.starts_with("public ") || attribute)
        {
            count += 1;
        }
        if declaration {
            attribute = false;
        }
    }
    count
}

pub(crate) fn graph_cycles(adjacency: &BTreeMap<String, Vec<String>>) -> Vec<Vec<String>> {
    fn visit(
        start: &str,
        node: &str,
        adjacency: &BTreeMap<String, Vec<String>>,
        path: &mut Vec<String>,
        output: &mut BTreeSet<Vec<String>>,
    ) {
        for next in adjacency.get(node).into_iter().flatten() {
            if next == start && path.len() > 1 {
                let mut members = path.clone();
                members.sort();
                members.dedup();
                output.insert(members);
            } else if !path.contains(next) {
                path.push(next.clone());
                visit(start, next, adjacency, path, output);
                path.pop();
            }
        }
    }
    let mut output = BTreeSet::new();
    for start in adjacency.keys() {
        visit(
            start,
            start,
            adjacency,
            &mut vec![start.clone()],
            &mut output,
        );
    }
    output.into_iter().collect()
}
