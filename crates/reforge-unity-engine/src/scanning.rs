use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use reforge_schema::CoverageLimitation;

use crate::{Config, Scan, assembly_scanning, asset_scanning, csharp_scanning};

pub(crate) struct ProjectFiles<'a> {
    pub(crate) root: &'a Path,
    pub(crate) paths: &'a [PathBuf],
    pub(crate) package_cache_paths: &'a [PathBuf],
    pub(crate) package_cache: bool,
}

pub(crate) fn scan_project(root: &Path, config: &Config) -> Result<Scan> {
    let mut paths = Vec::new();
    collect_files(&root.join("Assets"), &mut paths)?;
    collect_files(&root.join("Packages"), &mut paths)?;
    paths.sort_by(|left, right| display(root, left).cmp(&display(root, right)));

    let package_cache_dir = root.join("Library/PackageCache");
    let package_cache = package_cache_dir.is_dir();
    let mut package_cache_paths = Vec::new();
    if package_cache {
        collect_files(&package_cache_dir, &mut package_cache_paths)?;
        package_cache_paths.sort_by(|left, right| display(root, left).cmp(&display(root, right)));
    }

    let files = ProjectFiles {
        root,
        paths: &paths,
        package_cache_paths: &package_cache_paths,
        package_cache,
    };
    let mut scan = Scan {
        assets: paths
            .iter()
            .filter(|path| extension(path) != Some("meta"))
            .count(),
        ..Scan::default()
    };
    scan_project_settings(root, &mut scan);
    asset_scanning::scan_meta_and_assets(&files, config, &mut scan)?;
    assembly_scanning::scan_assemblies(&files, config, &mut scan)?;
    csharp_scanning::scan_csharp(root, &paths, config, &mut scan)?;
    scan_build_settings(root, &paths, &mut scan);
    Ok(scan)
}

fn scan_project_settings(root: &Path, scan: &mut Scan) {
    let settings =
        fs::read_to_string(root.join("ProjectSettings/EditorSettings.asset")).unwrap_or_default();
    let force_text = settings
        .lines()
        .any(|line| line.trim() == "m_SerializationMode: 2");
    if !force_text {
        scan.limitations.push(CoverageLimitation {
            code: "non_text_serialization".into(),
            count: 1,
            message: "binary assets cannot be reference-checked".into(),
        });
        scan.push_simple(
            "non_text_serialization",
            "ProjectSettings/EditorSettings.asset",
            "Unity project is not configured for Force Text serialization",
        );
    }
}

fn scan_build_settings(root: &Path, paths: &[PathBuf], scan: &mut Scan) {
    let settings = fs::read_to_string(root.join("ProjectSettings/EditorBuildSettings.asset"))
        .unwrap_or_default();
    let included = settings
        .lines()
        .filter_map(|line| line.trim().strip_prefix("path:").map(str::trim))
        .collect::<BTreeSet<_>>();
    for path in paths.iter().filter(|path| extension(path) == Some("unity")) {
        let scene = display(root, path);
        if scene.starts_with("Assets/") && !included.contains(scene.as_str()) {
            scan.push_simple(
                "scene_build_drift",
                &scene,
                "Unity scene is not listed in EditorBuildSettings",
            );
        }
    }
}

pub(crate) fn is_editor_path(display_path: &str) -> bool {
    display_path
        .split('/')
        .any(|part| part.eq_ignore_ascii_case("editor"))
}

pub(crate) fn meta_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.meta", path.display()))
}

pub(crate) fn collect_files(root: &Path, output: &mut Vec<PathBuf>) -> Result<()> {
    if !root.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_files(&path, output)?;
        } else {
            output.push(path);
        }
    }
    Ok(())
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
