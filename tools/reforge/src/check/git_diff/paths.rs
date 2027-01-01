use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};
pub(in crate::check) use reforge_engine::api::normalize_control_path as normalize_rel_path;

use crate::fs_util::strip_base_prefix;

pub(super) fn join_scan_relative(scan_relative: &str, rel: &str) -> String {
    if scan_relative.is_empty() {
        rel.to_string()
    } else {
        format!("{scan_relative}/{rel}")
    }
}

pub(super) fn relative_to_base(path: &Path, base: &Path) -> String {
    strip_base_prefix(path, base).unwrap_or_default()
}

pub(super) fn path_is_under_dir(path: &str, dir: &str) -> bool {
    let norm_dir = normalize_rel_path(dir);
    if norm_dir.is_empty() || norm_dir == "." {
        return true;
    }
    let norm_path = normalize_rel_path(path);
    paths_equal_platform(&norm_path, &norm_dir)
        || strip_prefix_platform(&norm_path, &norm_dir).is_some_and(|rest| rest.starts_with('/'))
}

pub(super) fn strip_scan_prefix(git_relative: &str, scan_relative: &str) -> Option<String> {
    let normalized = normalize_rel_path(git_relative);
    if scan_relative.is_empty() {
        return Some(normalized);
    }
    let scan_norm = normalize_rel_path(scan_relative);
    if let Some(rest) =
        strip_prefix_platform(&normalized, &scan_norm).and_then(|r| r.strip_prefix('/'))
    {
        return Some(normalize_rel_path(rest));
    }
    paths_equal_platform(&normalized, &scan_norm).then(|| {
        Path::new(&normalized)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(normalized)
    })
}

fn strip_prefix_platform<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    #[cfg(windows)]
    {
        if text.len() >= prefix.len()
            && text.is_char_boundary(prefix.len())
            && text[..prefix.len()].eq_ignore_ascii_case(prefix)
        {
            return Some(&text[prefix.len()..]);
        }
        let mut chars = text.char_indices();
        for p in prefix.chars() {
            let (_, t) = chars.next()?;
            if !t.to_lowercase().eq(p.to_lowercase()) {
                return None;
            }
        }
        Some(&text[chars.next().map_or(text.len(), |(idx, _)| idx)..])
    }
    #[cfg(not(windows))]
    {
        text.strip_prefix(prefix)
    }
}

pub(super) fn paths_equal_platform(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        a.eq_ignore_ascii_case(b)
            || a.chars()
                .flat_map(char::to_lowercase)
                .eq(b.chars().flat_map(char::to_lowercase))
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

pub(super) fn map_get_platform<'a, V>(map: &'a BTreeMap<String, V>, key: &str) -> Option<&'a V> {
    map.get(key).or_else(|| {
        cfg!(windows)
            .then(|| {
                map.iter()
                    .find(|(k, _)| paths_equal_platform(k, key))
                    .map(|(_, v)| v)
            })
            .flatten()
    })
}

pub(super) fn map_remove_platform<V>(map: &mut BTreeMap<String, V>, key: &str) -> Option<V> {
    if let Some(entry) = map.remove(key) {
        return Some(entry);
    }
    cfg!(windows)
        .then(|| map.keys().find(|k| paths_equal_platform(k, key)).cloned())
        .flatten()
        .and_then(|matched| map.remove(&matched))
}

pub(super) fn set_contains_platform(set: &BTreeSet<String>, key: &str) -> bool {
    set.contains(key) || (cfg!(windows) && set.iter().any(|path| paths_equal_platform(path, key)))
}

pub(super) fn decode_text_bytes(bytes: &[u8]) -> Option<String> {
    reforge_engine::api::decode_source_bytes(bytes).filter(|t| !t.contains('\0'))
}

fn read_file_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("failed to read {}", path.display())),
    }
}

pub(super) fn read_regular_file_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => read_file_bytes(path),
        Ok(_) => Ok(None),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("failed to inspect {}", path.display())),
    }
}

pub(super) fn read_text_file(path: &Path) -> Result<Option<String>> {
    Ok(read_regular_file_bytes(path)?.and_then(|bytes| decode_text_bytes(&bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_decode_and_classify_paths() {
        assert_eq!(
            strip_base_prefix(Path::new("foo/bar"), Path::new("/repo")),
            None
        );
        assert_eq!(
            strip_base_prefix(
                Path::new(r"C:\Work\Repo\..\Other\a.rs"),
                Path::new(r"C:\Work\Repo")
            ),
            None
        );
        assert_eq!(
            strip_base_prefix(
                Path::new(r"C:\Work\Repo\src\a.rs"),
                Path::new(r"c:\work\repo")
            ),
            Some("src/a.rs".into())
        );

        assert_eq!(decode_text_bytes(b"hello\n"), Some("hello\n".into()));
        assert_eq!(decode_text_bytes(b"bin\0data"), None);

        assert_eq!(join_scan_relative("", "src/lib.rs"), "src/lib.rs");
        assert_eq!(join_scan_relative("pkg", "src/lib.rs"), "pkg/src/lib.rs");
        assert_eq!(
            strip_scan_prefix("pkg/src/lib.rs", "pkg"),
            Some("src/lib.rs".into())
        );
        assert!(path_is_under_dir("src/app.rs", "src") && !path_is_under_dir("src2/app.rs", "src"));

        #[cfg(windows)]
        {
            assert_eq!(
                strip_scan_prefix("SubPkg/src/App.rs", "subpkg"),
                Some("src/App.rs".into())
            );
            assert!(
                path_is_under_dir("SRC/app.rs", "src") && !path_is_under_dir("src2/app.rs", "src")
            );
        }
    }
}
