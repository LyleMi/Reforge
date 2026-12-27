use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use crate::pathing::strip_verbatim_prefix;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AsmdefProbe {
    None,
    NonTest,
    Test,
}

pub(super) struct AsmdefCache {
    root: PathBuf,
    entries: HashMap<PathBuf, AsmdefProbe>,
}

impl AsmdefCache {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            root: strip_verbatim_prefix(root),
            entries: HashMap::new(),
        }
    }

    pub(super) fn is_test_assembly(&mut self, path: &Path) -> bool {
        if path.extension().and_then(|value| value.to_str()) != Some("cs") {
            return false;
        }
        let mut current = path.parent().map(strip_verbatim_prefix);
        for _ in 0..12 {
            let Some(directory) = current else { break };
            if !directory.starts_with(&self.root) {
                break;
            }
            let probe = *self
                .entries
                .entry(directory.clone())
                .or_insert_with(|| probe_directory_asmdef(&directory));
            match probe {
                AsmdefProbe::Test => return true,
                AsmdefProbe::NonTest => return false,
                AsmdefProbe::None => {}
            }
            if directory == self.root {
                break;
            }
            current = directory.parent().map(Path::to_path_buf);
        }
        false
    }
}

pub(super) fn is_test_path_by_name(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };

    if file_name == "tests.rs"
        || file_name.starts_with("test_")
        || file_name.contains(".test.")
        || file_name.contains(".spec.")
        || file_name.ends_with("_test.go")
        || file_name.ends_with("_test.py")
        || file_name.ends_with("_test.rs")
        || file_name.ends_with("_tests.rs")
    {
        return true;
    }

    path.components().any(|component| {
        component.as_os_str().to_str().is_some_and(|name| {
            let normalized = name.to_ascii_lowercase();
            matches!(
                normalized.as_str(),
                "test" | "tests" | "__tests__" | "spec" | "specs" | "editmode" | "playmode"
            ) || normalized.ends_with("_tests")
                || normalized.ends_with("-tests")
        })
    })
}

pub(super) fn is_test_path_with_cache(path: &Path, asmdef_cache: &Mutex<AsmdefCache>) -> bool {
    is_test_path_by_name(path)
        || asmdef_cache
            .lock()
            .expect("asmdef cache mutex poisoned")
            .is_test_assembly(path)
}

pub(crate) fn is_test_source(path: &Path) -> bool {
    is_test_path_by_name(path) || nearest_asmdef_is_test_assembly(path)
}

pub(super) fn is_csharp_test_source(path: &Path, source: &str) -> bool {
    path.extension().and_then(|value| value.to_str()) == Some("cs")
        && (source.contains("[Test]") || source.contains("[UnityTest]"))
}

pub(super) fn csharp_source_declares_tests(path: &Path) -> bool {
    path.extension().and_then(|value| value.to_str()) == Some("cs")
        && fs::read_to_string(path).is_ok_and(|source| is_csharp_test_source(path, &source))
}

fn global_asmdef_cache() -> &'static Mutex<HashMap<PathBuf, (Option<SystemTime>, AsmdefProbe)>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (Option<SystemTime>, AsmdefProbe)>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_directory_asmdef(directory: &Path) -> AsmdefProbe {
    let mtime = fs::metadata(directory)
        .ok()
        .and_then(|meta| meta.modified().ok());
    {
        let cache = global_asmdef_cache()
            .lock()
            .expect("global asmdef cache mutex poisoned");
        if let Some((cached_mtime, probe)) = cache.get(directory)
            && *cached_mtime == mtime
        {
            return *probe;
        }
    }
    let probe = probe_directory_asmdef(directory);
    let mut cache = global_asmdef_cache()
        .lock()
        .expect("global asmdef cache mutex poisoned");
    cache.insert(directory.to_path_buf(), (mtime, probe));
    probe
}

fn nearest_asmdef_is_test_assembly(path: &Path) -> bool {
    if path.extension().and_then(|value| value.to_str()) != Some("cs") {
        return false;
    }
    let mut current = path.parent();
    for _ in 0..12 {
        let Some(directory) = current else { break };
        if directory.as_os_str().is_empty() {
            break;
        }
        match cached_directory_asmdef(directory) {
            AsmdefProbe::Test => return true,
            AsmdefProbe::NonTest => return false,
            AsmdefProbe::None => {}
        }
        if directory.join(".git").exists() || directory.join("reforge.toml").exists() {
            break;
        }
        current = directory.parent();
    }
    false
}

fn probe_directory_asmdef(directory: &Path) -> AsmdefProbe {
    let Ok(entries) = fs::read_dir(directory) else {
        return AsmdefProbe::None;
    };
    let mut found_any = false;
    for candidate in entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|candidate| {
            candidate.extension().and_then(|value| value.to_str()) == Some("asmdef")
        })
    {
        found_any = true;
        if fs::read_to_string(candidate).is_ok_and(|source| source.contains("TestAssemblies")) {
            return AsmdefProbe::Test;
        }
    }
    if found_any {
        AsmdefProbe::NonTest
    } else {
        AsmdefProbe::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn recognizes_rust_external_test_modules() {
        assert!(is_test_source(Path::new(
            "src/detectors/data_flow/tests.rs"
        )));
        assert!(is_test_source(Path::new("src/scanner_tests.rs")));
        assert!(!is_test_source(Path::new("src/contests.rs")));
    }

    #[test]
    fn asmdef_cache_stops_at_workspace_root() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = std::env::temp_dir().join(format!(
            "reforge-asmdef-boundary-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let workspace = parent.join("project");
        let scripts = workspace.join("Assets/Scripts");
        fs::create_dir_all(&scripts).unwrap();
        fs::write(
            parent.join("OutsideTests.asmdef"),
            r#"{ "optionalUnityReferences": ["TestAssemblies"] }"#,
        )
        .unwrap();
        let cs_file = scripts.join("Player.cs");
        fs::write(&cs_file, "public class Player {}\n").unwrap();

        let mut cache = AsmdefCache::new(&workspace);
        assert!(!cache.is_test_assembly(&cs_file));

        let test_dir = workspace.join("Assets/MyChecks");
        fs::create_dir_all(&test_dir).unwrap();
        fs::write(
            test_dir.join("Checks.asmdef"),
            r#"{ "optionalUnityReferences": ["TestAssemblies"] }"#,
        )
        .unwrap();
        let test_cs = test_dir.join("CheckPlayer.cs");
        fs::write(&test_cs, "public class CheckPlayer {}\n").unwrap();
        let mut cache = AsmdefCache::new(&workspace);
        assert!(cache.is_test_assembly(&test_cs));

        let _ = fs::remove_dir_all(parent);
    }
}
