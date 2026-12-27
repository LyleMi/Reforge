use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use reforge_schema::CoverageLimitation;

use crate::scan_support::{ProjectFiles, display, extension};
use crate::{Config, Scan, assembly_scanning, asset_scanning, csharp_scanning};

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

fn collect_files(root: &Path, output: &mut Vec<PathBuf>) -> Result<()> {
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
