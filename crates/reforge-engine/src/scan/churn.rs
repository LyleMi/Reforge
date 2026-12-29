use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::execution::{
    ChurnMode, DEFAULT_CHURN_MAX_COMMIT_LINES, DEFAULT_CHURN_WINDOW_DAYS, EffectiveConfig,
};
use crate::model::{ChurnFileMetric, ChurnSummary, RawMetrics};

use crate::pathing::{display_path, relative_path};

pub(super) fn collect_churn_metrics(
    root: &Path,
    args: &EffectiveConfig,
    raw_metrics: &mut RawMetrics,
) -> Result<ChurnSummary> {
    let mode = args.churn.unwrap_or(ChurnMode::Auto);
    let window_days = args.churn_window_days.unwrap_or(DEFAULT_CHURN_WINDOW_DAYS);
    let max_commit_lines = args
        .churn_max_commit_lines
        .unwrap_or(DEFAULT_CHURN_MAX_COMMIT_LINES);

    if mode == ChurnMode::Off {
        return Ok(ChurnSummary {
            mode,
            enabled: false,
            status: "disabled".to_string(),
            reason: Some("churn collection disabled by configuration".to_string()),
            window_days,
            max_commit_lines,
        });
    }

    match collect_git_churn(root, window_days, max_commit_lines, args.reproducible) {
        Ok(churn_by_path) => {
            for file_metric in &mut raw_metrics.files {
                if let Some(churn) = churn_by_path.get(&file_metric.path) {
                    file_metric.churn = churn.clone();
                }
            }

            Ok(ChurnSummary {
                mode,
                enabled: true,
                status: "enabled".to_string(),
                reason: None,
                window_days,
                max_commit_lines,
            })
        }
        Err(error) if mode == ChurnMode::Auto => Ok(ChurnSummary {
            mode,
            enabled: false,
            status: "unavailable".to_string(),
            reason: Some(error.to_string()),
            window_days,
            max_commit_lines,
        }),
        Err(error) => Err(error),
    }
}

fn collect_git_churn(
    root: &Path,
    window_days: usize,
    max_commit_lines: usize,
    reproducible: bool,
) -> Result<BTreeMap<String, ChurnFileMetric>> {
    let command_root = if root.is_file() {
        root.parent().unwrap_or(root)
    } else {
        root
    };
    let git_root_output = Command::new("git")
        .arg("-C")
        .arg(command_root)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .context("failed to run git rev-parse")?;
    if !git_root_output.status.success() {
        anyhow::bail!("scan root is not inside a git repository");
    }

    let git_root_text = String::from_utf8_lossy(&git_root_output.stdout);
    let raw_git_root = PathBuf::from(git_root_text.trim());
    let git_root = std::fs::canonicalize(&raw_git_root).unwrap_or(raw_git_root);

    let head_check = Command::new("git")
        .arg("-C")
        .arg(&git_root)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .output()
        .context("failed to inspect git HEAD")?;
    if !head_check.status.success() {
        return Ok(BTreeMap::new());
    }

    let scan_relative = relative_to_git_root(root, &git_root);
    let since_arg = compute_since_arg(&git_root, window_days, reproducible);
    let mut command = Command::new("git");
    command
        .args(["-c", "core.quotepath=false"])
        .arg("-C")
        .arg(&git_root)
        .args([
            "log",
            "--no-merges",
            &since_arg,
            "--numstat",
            "--format=commit:%H%x09%an",
        ]);
    if !scan_relative.is_empty() {
        command.arg("--").arg(&scan_relative);
    }
    let log_output = command.output().context("failed to run git log")?;
    if !log_output.status.success() {
        anyhow::bail!("failed to collect git churn");
    }

    let churn_by_relative_path = parse_git_numstat_churn(
        &String::from_utf8_lossy(&log_output.stdout),
        &scan_relative,
        max_commit_lines,
    );
    Ok(churn_by_relative_path
        .into_iter()
        .map(|(path, churn)| {
            (
                relative_path(root, &display_path(&git_root.join(path))),
                churn,
            )
        })
        .collect())
}

fn compute_since_arg(git_root: &Path, window_days: usize, reproducible: bool) -> String {
    if reproducible
        && let Ok(out) = Command::new("git")
            .arg("-C")
            .arg(git_root)
            .args(["show", "-s", "--format=%ct", "HEAD"])
            .output()
        && out.status.success()
        && let Ok(head_epoch) = String::from_utf8_lossy(&out.stdout).trim().parse::<i64>()
    {
        let window_secs = (window_days as i64).saturating_mul(86_400);
        let since_epoch = head_epoch.saturating_sub(window_secs).max(0);
        return format!("--since=@{since_epoch}");
    }
    format!("--since={window_days} days ago")
}

#[derive(Debug, Clone)]
struct PendingCommitChurn {
    author: String,
    files: Vec<(String, usize, usize)>,
    total_lines: usize,
}

pub(super) fn parse_git_numstat_churn(
    output: &str,
    scan_relative: &str,
    max_commit_lines: usize,
) -> BTreeMap<String, ChurnFileMetric> {
    let mut churn_by_path = BTreeMap::<String, ChurnFileMetric>::new();
    let mut authors_by_path = BTreeMap::<String, BTreeSet<String>>::new();
    let mut pending: Option<PendingCommitChurn> = None;

    for line in output.lines() {
        if let Some(header) = line.strip_prefix("commit:") {
            flush_pending_commit(
                &mut churn_by_path,
                &mut authors_by_path,
                pending.take(),
                max_commit_lines,
            );
            let author = header
                .split_once('\t')
                .map(|(_, author)| author)
                .unwrap_or_default()
                .to_string();
            pending = Some(PendingCommitChurn {
                author,
                files: Vec::new(),
                total_lines: 0,
            });
            continue;
        }

        let Some(commit) = pending.as_mut() else {
            continue;
        };
        let fields = line.split('\t').collect::<Vec<_>>();
        if fields.len() < 3 || fields[0] == "-" || fields[1] == "-" {
            continue;
        }
        let Ok(added) = fields[0].parse::<usize>() else {
            continue;
        };
        let Ok(deleted) = fields[1].parse::<usize>() else {
            continue;
        };
        let path = normalize_git_numstat_path(fields[2]);
        if !path_in_scan_root(&path, scan_relative) {
            continue;
        }
        commit.total_lines += added + deleted;
        commit.files.push((path, added, deleted));
    }

    flush_pending_commit(
        &mut churn_by_path,
        &mut authors_by_path,
        pending,
        max_commit_lines,
    );
    for (path, authors) in authors_by_path {
        if let Some(metric) = churn_by_path.get_mut(&path) {
            metric.authors_count = authors.len();
        }
    }
    churn_by_path
}

fn flush_pending_commit(
    churn_by_path: &mut BTreeMap<String, ChurnFileMetric>,
    authors_by_path: &mut BTreeMap<String, BTreeSet<String>>,
    pending: Option<PendingCommitChurn>,
    max_commit_lines: usize,
) {
    let Some(pending) = pending else {
        return;
    };
    if pending.total_lines > max_commit_lines {
        return;
    }

    for (path, added, deleted) in pending.files {
        let metric = churn_by_path.entry(path.clone()).or_default();
        metric.commits_touched += 1;
        metric.lines_added += added;
        metric.lines_deleted += deleted;
        metric.recent_weighted_churn += added + deleted;
        if !pending.author.is_empty() {
            authors_by_path
                .entry(path)
                .or_default()
                .insert(pending.author.clone());
        }
    }
}

fn normalize_git_numstat_path(path: &str) -> String {
    let resolved = if let Some((open, close, new_part)) = find_brace_rename(path) {
        let prefix = &path[..open];
        let suffix = &path[close + 1..];
        collapse_slashes(&format!("{prefix}{new_part}{suffix}"))
    } else if let Some((_, new_path)) = path.rsplit_once(" => ") {
        new_path.to_string()
    } else {
        path.to_string()
    };
    resolved
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_string()
}

fn find_brace_rename(path: &str) -> Option<(usize, usize, &str)> {
    let mut search_from = 0;
    while let Some(rel_open) = path[search_from..].find('{') {
        let open = search_from + rel_open;
        let rel_close = path[open + 1..].find('}')?;
        let close = open + 1 + rel_close;
        let inside = &path[open + 1..close];
        if let Some((_, new_part)) = inside.split_once(" => ") {
            return Some((open, close, new_part));
        }
        search_from = close + 1;
    }
    None
}

fn collapse_slashes(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let mut out = String::with_capacity(normalized.len());
    let mut prev_slash = false;
    for ch in normalized.chars() {
        if ch == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            out.push(ch);
            prev_slash = false;
        }
    }
    out
}

fn path_in_scan_root(path: &str, scan_relative: &str) -> bool {
    scan_relative.is_empty()
        || path == scan_relative
        || path
            .strip_prefix(scan_relative)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn relative_to_git_root(root: &Path, git_root: &Path) -> String {
    if let Ok(relative) = root.strip_prefix(git_root) {
        return path_to_git_slash(relative);
    }
    let canonical_root = std::fs::canonicalize(root).ok();
    let canonical_git = std::fs::canonicalize(git_root).ok();
    match (canonical_root, canonical_git) {
        (Some(canonical_root), Some(canonical_git)) => canonical_root
            .strip_prefix(&canonical_git)
            .ok()
            .map(path_to_git_slash)
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn path_to_git_slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn git(dir: &Path, args: &[&str]) {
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

    #[test]
    fn collect_git_churn_scopes_to_scan_subdirectory() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let repo = std::env::temp_dir().join(format!("reforge-churn-scope-{suffix}"));
        std::fs::create_dir_all(repo.join("tools")).unwrap();
        std::fs::create_dir_all(repo.join("other")).unwrap();

        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "Test User"]);

        std::fs::write(repo.join("tools/a.py"), "def a():\n    return 1\n").unwrap();
        std::fs::write(repo.join("other/b.py"), "def b():\n    return 2\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "initial"]);

        std::fs::write(repo.join("other/b.py"), "def b():\n    return 3\n\n\n").unwrap();
        git(&repo, &["add", "other/b.py"]);
        git(&repo, &["commit", "-q", "-m", "other change"]);

        let tools_root = std::fs::canonicalize(repo.join("tools")).unwrap();
        let churn = collect_git_churn(&tools_root, 30, 5000, false).unwrap();

        assert_eq!(churn.get("a.py").map(|m| m.commits_touched), Some(1));
        assert_eq!(churn.len(), 1);

        let single_file_root = tools_root.join("a.py");
        let single_churn = collect_git_churn(&single_file_root, 30, 5000, false).unwrap();
        assert_eq!(single_churn.get("a.py").map(|m| m.commits_touched), Some(1));
        assert_eq!(single_churn.len(), 1);

        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn normalizes_git_brace_rename_paths() {
        assert_eq!(
            normalize_git_numstat_path("src/{old => new}/lib.rs"),
            "src/new/lib.rs"
        );
        assert_eq!(
            normalize_git_numstat_path("src/{id}/{old => new}.ts"),
            "src/{id}/new.ts"
        );
        assert_eq!(
            normalize_git_numstat_path("src/{ => sub}/lib.rs"),
            "src/sub/lib.rs"
        );
        assert_eq!(
            normalize_git_numstat_path("src/{sub => }/lib.rs"),
            "src/lib.rs"
        );
        assert_eq!(
            normalize_git_numstat_path("{old => new}/lib.rs"),
            "new/lib.rs"
        );
        assert_eq!(normalize_git_numstat_path("{old => }/lib.rs"), "lib.rs");
        assert_eq!(
            normalize_git_numstat_path("src/{old.rs => new.rs}"),
            "src/new.rs"
        );
        assert_eq!(
            normalize_git_numstat_path("old/a.rs => new/b.rs"),
            "new/b.rs"
        );
        assert_eq!(normalize_git_numstat_path("src/{id}.ts"), "src/{id}.ts");
    }
}
