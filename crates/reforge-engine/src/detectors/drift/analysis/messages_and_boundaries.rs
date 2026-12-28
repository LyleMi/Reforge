use std::collections::BTreeMap;
use std::path::Path;

use crate::detectors::similarity::SourceFile;
use crate::index::is_test_path;

use super::super::{BoundaryInventory, BypassKind};
use super::constants::{
    CONFIG_BOUNDARY_WORDS, FS_BOUNDARY_WORDS, HTTP_BOUNDARY_WORDS, LOG_BOUNDARY_WORDS, WORD_CONFIG,
};
use super::naming::path_words;

pub(in crate::detectors::drift) fn parallel_implementation_message(
    key: &str,
    count: usize,
) -> String {
    format!("capability `{key}` has {count} parallel-looking implementations")
}

pub(in crate::detectors::drift) fn shadowed_abstraction_message(key: &str, count: usize) -> String {
    format!("helper abstraction `{key}` is shadowed in {count} locations")
}

pub(in crate::detectors::drift) fn config_key_drift_message(key: &str, count: usize) -> String {
    format!("config or route key {key:?} appears in {count} locations")
}

pub(in crate::detectors::drift) fn fixture_factory_drift_message(
    key: &str,
    count: usize,
) -> String {
    format!("test fixture factory concept `{key}` appears in {count} locations")
}

pub(in crate::detectors::drift) fn boundary_inventories(
    files: &[SourceFile],
) -> BTreeMap<Option<String>, BoundaryInventory> {
    let mut inventories: BTreeMap<Option<String>, BoundaryInventory> = BTreeMap::new();
    for file in files.iter().filter(|file| !is_test_path(&file.path)) {
        let words = path_words(&file.path);
        let entry = inventories.entry(package_prefix(&file.path)).or_default();
        entry.http |= has_boundary_word(&words, BypassKind::Http);
        entry.config |= has_boundary_word(&words, BypassKind::Config);
        entry.filesystem |= has_boundary_word(&words, BypassKind::Filesystem);
        entry.logging |= has_boundary_word(&words, BypassKind::Logging);
    }
    inventories
}

pub(in crate::detectors::drift) fn package_prefix(path: &Path) -> Option<String> {
    let components = path
        .components()
        .filter_map(|part| match part {
            std::path::Component::Normal(value) => Some(value.to_string_lossy()),
            _ => None,
        })
        .collect::<Vec<_>>();
    if let Some(pair) = components.windows(2).find(|pair| {
        matches!(
            pair[0].as_ref(),
            "crates" | "tools" | "packages" | "apps" | "services" | "libs" | "modules"
        )
    }) {
        return Some(format!("{}/{}", pair[0], pair[1]));
    }
    if let Some(src_idx) = components.iter().position(|part| part.as_ref() == "src") {
        if src_idx == 0 {
            return Some("src".to_string());
        }
        return Some(
            components[..=src_idx]
                .iter()
                .map(|part| part.as_ref())
                .collect::<Vec<_>>()
                .join("/"),
        );
    }
    None
}

pub(in crate::detectors::drift) fn is_boundary_file(path: &Path, kind: BypassKind) -> bool {
    has_boundary_word(&path_words(path), kind)
}

fn has_boundary_word(words: &[String], kind: BypassKind) -> bool {
    let boundary_words = kind.boundary_words();
    words
        .iter()
        .any(|word| boundary_words.contains(&word.as_str()))
}

impl BoundaryInventory {
    pub(in crate::detectors::drift) fn has(self, kind: BypassKind) -> bool {
        match kind {
            BypassKind::Http => self.http,
            BypassKind::Config => self.config,
            BypassKind::Filesystem => self.filesystem,
            BypassKind::Logging => self.logging,
        }
    }
}

impl BypassKind {
    fn boundary_words(self) -> &'static [&'static str] {
        match self {
            BypassKind::Http => HTTP_BOUNDARY_WORDS,
            BypassKind::Config => CONFIG_BOUNDARY_WORDS,
            BypassKind::Filesystem => FS_BOUNDARY_WORDS,
            BypassKind::Logging => LOG_BOUNDARY_WORDS,
        }
    }

    pub(in crate::detectors::drift) fn label(self) -> &'static str {
        match self {
            BypassKind::Http => "HTTP",
            BypassKind::Config => WORD_CONFIG,
            BypassKind::Filesystem => "filesystem",
            BypassKind::Logging => "logging",
        }
    }
}
