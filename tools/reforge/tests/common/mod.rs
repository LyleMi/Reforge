use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[allow(dead_code, reason = "shared across integration test crates")]
pub struct TestWorkspace {
    path: PathBuf,
}

#[allow(dead_code, reason = "shared across integration test crates")]
impl TestWorkspace {
    pub fn new(name: &str) -> Self {
        Self {
            path: temp_dir(name),
        }
    }

    pub fn git_repo(name: &str) -> Self {
        let ws = Self::new(name);
        init_git(&ws.path);
        ws
    }

    pub fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let path = self.path.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, contents).unwrap();
        path
    }

    pub fn git(&self, args: &[&str]) {
        git(&self.path, args);
    }

    pub fn commit_all(&self, msg: &str) {
        commit_all(&self.path, msg);
    }

    pub fn analyze_json(&self) -> serde_json::Value {
        analyze_json(&self.path)
    }

    pub fn check_json(&self, extra_args: &[&str]) -> (Output, serde_json::Value) {
        let output = binary()
            .arg("check")
            .arg(&self.path)
            .args(extra_args)
            .args(["--output", "json"])
            .output()
            .unwrap();
        let parsed = serde_json::from_slice(&output.stdout).unwrap_or(serde_json::Value::Null);
        (output, parsed)
    }

    pub fn map_json(&self) -> (Output, serde_json::Value) {
        let output = binary()
            .args(["map", self.path.to_str().unwrap(), "--output", "json"])
            .output()
            .unwrap();
        let parsed = serde_json::from_slice(&output.stdout).unwrap_or(serde_json::Value::Null);
        (output, parsed)
    }
}

impl Deref for TestWorkspace {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[allow(dead_code, reason = "shared across integration test crates")]
pub fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_reforge"))
}

#[allow(dead_code, reason = "shared across integration test crates")]
pub fn temp_dir(name: &str) -> PathBuf {
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("reforge-test-{name}-{suffix}-{seq}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[allow(dead_code, reason = "shared across integration test crates")]
pub fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git should execute");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

#[allow(dead_code, reason = "shared across integration test crates")]
pub fn init_git(dir: &Path) {
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "user.name", "Test User"]);
}

#[allow(dead_code, reason = "shared across integration test crates")]
pub fn commit_all(dir: &Path, msg: &str) {
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", msg]);
}

#[allow(dead_code, reason = "shared across integration test crates")]
pub fn analyze_json(root: &Path) -> serde_json::Value {
    let output = binary()
        .args([
            "analyze",
            root.to_str().unwrap(),
            "--output",
            "json",
            "--reproducible",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[allow(dead_code, reason = "shared across integration test crates")]
pub fn issue_messages(report: &serde_json::Value) -> Vec<String> {
    report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|iss| iss["evidence"].as_array().unwrap())
        .map(|ev| ev["message"].as_str().unwrap().to_string())
        .collect()
}

#[allow(dead_code, reason = "shared across integration test crates")]
pub fn finding_messages(check_output: &serde_json::Value) -> Vec<String> {
    check_output["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["message"].as_str().map(ToString::to_string))
        .collect()
}
