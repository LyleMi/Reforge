use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::Result;
pub(crate) use reforge_engine::api::dir_of_path;
use reforge_engine::api::{
    is_test_path, normalize_control_path, normalize_lookup_path, resolve_scan_root,
    strip_root_prefix, strip_verbatim_prefix,
};

use crate::CONFIG_NAME;

pub(crate) fn strip_utf8_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

pub(crate) fn ignore_broken_pipe(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}

pub(crate) fn ignore_broken_pipe_anyhow(result: Result<()>) -> Result<()> {
    match result {
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io_err| io_err.kind() == ErrorKind::BrokenPipe) =>
        {
            Ok(())
        }
        other => other,
    }
}

pub(crate) fn ensure_parent_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

pub(crate) fn write_stdout_bytes(bytes: &[u8]) -> Result<()> {
    Ok(ignore_broken_pipe(
        std::io::stdout().lock().write_all(bytes),
    )?)
}

pub(crate) fn write_text_output(path: Option<&Path>, rendered: &str) -> Result<()> {
    if let Some(path) = path {
        ensure_parent_dir(path)?;
        std::fs::write(path, rendered)?;
    } else {
        write_stdout_bytes(rendered.as_bytes())?;
    }
    Ok(())
}

pub(crate) fn strip_base_prefix(path: &Path, base: &Path) -> Option<String> {
    strip_root_prefix(path, base).map(|rel| normalize_control_path(&rel.to_string_lossy()))
}

pub(crate) fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

/// Enumerate candidate `reforge.toml` paths walking upward from `start_dir`.
/// When `stop_at` is `Some(root)`, stops at `root` (returning empty if `start_dir` is outside `root`).
/// When `stop_at` is `None`, stops at the nearest `.git` directory or filesystem root.
pub(crate) fn ancestor_config_candidates(start_dir: &Path, stop_at: Option<&Path>) -> Vec<PathBuf> {
    let start = resolve_best_effort(start_dir);
    let stop_root = stop_at.map(resolve_best_effort);
    if let Some(root) = stop_root.as_deref()
        && strip_root_prefix(&start, root).is_none()
    {
        return Vec::new();
    }
    let mut paths = Vec::new();
    let mut current = start.as_path();
    loop {
        paths.push(current.join(CONFIG_NAME));
        let reached_stop = match stop_root.as_deref() {
            Some(root) => strip_base_prefix(current, root).is_none_or(|rel| rel.is_empty()),
            None => current.join(".git").exists(),
        };
        if reached_stop {
            break;
        }
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent;
    }
    paths
}

pub(crate) fn resolve_best_effort(path: &Path) -> PathBuf {
    let stripped = strip_verbatim_prefix(path);
    let anchored = if stripped.is_absolute() {
        stripped
    } else {
        std::env::current_dir()
            .map(|cwd| strip_verbatim_prefix(&cwd).join(&stripped))
            .unwrap_or(stripped)
    };
    let lexical = normalize_lookup_path(&anchored);
    let mut suffix = Vec::new();
    let mut current = lexical.as_path();
    loop {
        if let Ok(mut canonical) = resolve_scan_root(current) {
            for part in suffix.iter().rev() {
                canonical.push(part);
            }
            return canonical;
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                suffix.push(name.to_os_string());
                current = parent;
            }
            _ => return lexical,
        }
    }
}

pub(crate) fn resolve_path_preserving_leaf(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
            resolve_best_effort(parent).join(name)
        }
        (Some(_), Some(name)) => resolve_best_effort(Path::new(".")).join(name),
        _ => resolve_best_effort(path),
    }
}

pub(crate) fn is_test_or_fixture_path(rel_path: &str) -> bool {
    is_test_path(Path::new(rel_path))
        || rel_path
            .split(['/', '\\'])
            .any(|seg| seg.eq_ignore_ascii_case("fixtures") || seg.eq_ignore_ascii_case("testdata"))
}

pub(crate) fn relative_path_between(base: &Path, target: &Path) -> Option<PathBuf> {
    let base_parts: Vec<Component<'_>> = base.components().collect();
    let target_parts: Vec<Component<'_>> = target.components().collect();
    let mut shared: usize = 0;
    while shared < base_parts.len()
        && shared < target_parts.len()
        && components_equal_platform(base_parts[shared], target_parts[shared])
    {
        shared += 1;
    }
    if shared == 0 {
        return None;
    }
    let mut out = PathBuf::new();
    for _ in shared..base_parts.len() {
        out.push("..");
    }
    for part in &target_parts[shared..] {
        out.push(part.as_os_str());
    }
    Some(out)
}

fn components_equal_platform(left: Component<'_>, right: Component<'_>) -> bool {
    if left == right {
        return true;
    }
    #[cfg(windows)]
    {
        std::mem::discriminant(&left) == std::mem::discriminant(&right)
            && left
                .as_os_str()
                .to_str()
                .zip(right.as_os_str().to_str())
                .is_some_and(|(a, b)| {
                    a.eq_ignore_ascii_case(b)
                        || a.chars()
                            .flat_map(char::to_lowercase)
                            .eq(b.chars().flat_map(char::to_lowercase))
                })
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_fixture_paths_and_computes_relative_paths() {
        assert!(is_test_or_fixture_path("pkg/Fixtures/case.rs"));
        assert!(is_test_or_fixture_path(r"pkg\TestData\sample.py"));
        assert!(!is_test_or_fixture_path("src/fixture.rs"));
        assert_eq!(
            relative_path_between(
                Path::new("/repo/packages/app"),
                Path::new("/repo/reforge.toml")
            ),
            Some(PathBuf::from("../../reforge.toml"))
        );
    }
}
