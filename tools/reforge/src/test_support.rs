use std::path::{Path, PathBuf};

pub(crate) struct TestGitRepo {
    pub(crate) dir: PathBuf,
}

impl TestGitRepo {
    pub(crate) fn new(label: &str) -> Self {
        let dir = Self::temp_dir(label);
        Self::init_at(&dir);
        Self { dir }
    }

    pub(crate) fn temp_dir(label: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "reforge-{label}-{}-{ns}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(crate) fn init_at(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        Self::git_in(dir, &["init", "-q"]);
        Self::git_in(dir, &["config", "user.email", "test@example.com"]);
        Self::git_in(dir, &["config", "user.name", "Test"]);
    }

    pub(crate) fn git_in(cwd: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .env("LC_ALL", "C")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        Self::git_in(&self.dir, args)
    }

    pub(crate) fn write(&self, rel: &str, content: impl AsRef<[u8]>) {
        let path = self.dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    pub(crate) fn commit_all(&self, msg: &str) {
        self.git(&["add", "."]);
        self.git(&["commit", "-q", "-m", msg]);
    }
}

impl Drop for TestGitRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
