use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::fs_util::{dir_of_path, resolve_best_effort};

use super::paths::{normalize_rel_path, paths_equal_platform};

fn git_command(cwd: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .env("LC_ALL", "C")
        .env("LANGUAGE", "C")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .arg("-C")
        .arg(cwd);
    command
}

fn is_missing_git_error(stderr: &str, include_object_errors: bool) -> bool {
    let lower = stderr.to_ascii_lowercase();
    let path_missing = lower.contains("does not exist in")
        || lower.contains("does not exist (neither on disk nor in the index)")
        || lower.contains("exists on disk, but not in");
    path_missing
        || (include_object_errors
            && (lower.contains("not a valid object name")
                || lower.contains("invalid object name")
                || lower.contains("exists, but not in")
                || lower.contains("is in the index, but not at stage")))
}

pub(crate) fn try_resolve_git_root(target: &Path) -> Result<Option<PathBuf>> {
    let output = git_command(dir_of_path(target))
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .context("failed to run git rev-parse")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.to_ascii_lowercase().contains("not a git repository") {
            return Ok(None);
        }
        bail!(
            "git rev-parse --show-toplevel failed for {}: {}",
            target.display(),
            stderr.trim()
        );
    }
    let raw = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    Ok(Some(resolve_best_effort(&raw)))
}

pub(super) fn resolve_git_root(target: &Path) -> Result<PathBuf> {
    try_resolve_git_root(target)?.ok_or_else(|| {
        anyhow::anyhow!(
            "target {} is not inside a git repository; pass --files <PATH> to check explicit files without git",
            target.display()
        )
    })
}

pub(crate) fn git_status_porcelain(git_root: &Path) -> Result<String> {
    run_git_with_paths(
        git_root,
        &["status", "--porcelain", "--untracked-files=normal"],
        &[],
    )
}

pub(super) fn git_has_head(git_root: &Path) -> Result<bool> {
    let output = git_command(git_root)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .output()
        .context("failed to run git rev-parse HEAD")?;
    if output.status.success() {
        return Ok(true);
    }
    if output.status.code() == Some(1) && output.stderr.is_empty() {
        return Ok(false);
    }
    bail!(
        "git rev-parse HEAD failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    )
}

pub(super) fn git_object_type(git_root: &Path, spec: &str) -> Result<Option<String>> {
    let output = git_command(git_root)
        .args(["cat-file", "-t", "--end-of-options", spec])
        .output()
        .context("failed to run git cat-file -t")?;
    if output.status.success() {
        let kind = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Ok((!kind.is_empty()).then_some(kind));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if is_missing_git_error(&stderr, true) {
        return Ok(None);
    }
    bail!("git cat-file -t {spec} failed: {}", stderr.trim())
}

pub(super) fn git_blob_exists(git_root: &Path, spec: &str) -> Result<bool> {
    Ok(git_object_type(git_root, spec)?.as_deref() == Some("blob"))
}

pub(super) fn git_show_single_blob(git_root: &Path, spec: &str) -> Result<Option<Vec<u8>>> {
    if !spec.contains(['\n', '\r']) {
        return Ok(git_cat_file_batch_blobs(git_root, &[spec.to_owned()])?
            .into_iter()
            .next()
            .flatten());
    }
    git_show_single_blob_direct(git_root, spec)
}

fn git_show_single_blob_direct(git_root: &Path, spec: &str) -> Result<Option<Vec<u8>>> {
    if !git_blob_exists(git_root, spec)? {
        return Ok(None);
    }
    let output = git_command(git_root)
        .args(["show", "--end-of-options", spec])
        .output()
        .context("failed to run git show")?;
    if output.status.success() {
        return Ok(Some(output.stdout));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if is_missing_git_error(&stderr, false) {
        return Ok(None);
    }
    bail!("git show {spec} failed: {}", stderr.trim())
}

pub(super) fn git_cat_file_batch_blobs(
    git_root: &Path,
    specs: &[String],
) -> Result<Vec<Option<Vec<u8>>>> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let mut results = vec![None; specs.len()];
    let (single_indices, batch_indices): (Vec<usize>, Vec<usize>) =
        (0..specs.len()).partition(|&i| specs[i].contains(['\n', '\r']));

    if !batch_indices.is_empty() {
        let mut child = git_command(git_root)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to spawn git cat-file --batch")?;
        let stdin = child.stdin.take().context("missing batch stdin")?;
        let stdout = child.stdout.take().context("missing batch stdout")?;
        let mut stderr = child.stderr.take().context("missing batch stderr")?;

        let (write_res, read_res, stderr_res) = std::thread::scope(|scope| {
            let indices = &batch_indices;
            let writer = scope.spawn(move || -> std::io::Result<()> {
                let mut w = BufWriter::new(stdin);
                for &idx in indices {
                    w.write_all(specs[idx].as_bytes())?;
                    w.write_all(b"\n")?;
                }
                w.flush()
            });
            let err_reader = scope.spawn(move || -> std::io::Result<String> {
                let mut buf = Vec::new();
                stderr.read_to_end(&mut buf)?;
                Ok(String::from_utf8_lossy(&buf).into_owned())
            });
            let read_res = read_cat_file_batch_stdout(stdout, &batch_indices, &mut results);
            (
                writer.join().expect("cat-file writer panicked"),
                read_res,
                err_reader.join().expect("cat-file stderr panicked"),
            )
        });
        let status = child
            .wait()
            .context("failed to wait for git cat-file --batch")?;
        let stderr_text = stderr_res.context("failed to read git cat-file --batch stderr")?;
        if !status.success() {
            bail!("git cat-file --batch failed: {}", stderr_text.trim());
        }
        write_res.context("failed to write specs to git cat-file --batch stdin")?;
        read_res?;
    }

    for idx in single_indices {
        results[idx] = git_show_single_blob_direct(git_root, &specs[idx])?;
    }
    Ok(results)
}

fn read_cat_file_batch_stdout(
    stdout: impl Read,
    batch_indices: &[usize],
    results: &mut [Option<Vec<u8>>],
) -> Result<()> {
    let mut reader = BufReader::new(stdout);
    let mut header_buf = Vec::new();
    for &idx in batch_indices {
        header_buf.clear();
        if reader
            .read_until(b'\n', &mut header_buf)
            .context("failed to read git cat-file --batch header")?
            == 0
        {
            bail!("unexpected EOF from git cat-file --batch");
        }
        let header = String::from_utf8_lossy(&header_buf);
        let header = header.trim_end_matches(['\n', '\r']);
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            results[idx] = None;
            continue;
        }
        let mut parts = header.split(' ');
        let (Some(_), Some(kind), Some(size_str), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            bail!("unexpected git cat-file --batch header: `{header}`");
        };
        let size: usize = size_str
            .parse()
            .with_context(|| format!("invalid git cat-file --batch object size `{size_str}`"))?;
        if kind == "blob" {
            let mut data = vec![0u8; size];
            reader
                .read_exact(&mut data)
                .context("failed to read git cat-file --batch blob body")?;
            results[idx] = Some(data);
        } else {
            let copied =
                std::io::copy(&mut reader.by_ref().take(size as u64), &mut std::io::sink())
                    .context("failed to skip non-blob git cat-file --batch body")?;
            if copied != size as u64 {
                bail!("unexpected EOF while skipping git cat-file --batch {kind} body");
            }
            results[idx] = None;
        }
        let mut trailer = [0u8; 1];
        reader
            .read_exact(&mut trailer)
            .context("failed to read git cat-file --batch trailing newline")?;
        if trailer[0] != b'\n' {
            bail!("expected newline after git cat-file --batch body");
        }
    }
    Ok(())
}

pub(super) fn git_entry_is_symlink(git_root: &Path, rev: &str, git_rel: &str) -> Result<bool> {
    let args: &[&str] = if rev.is_empty() {
        &["ls-files", "-s", "-z"]
    } else {
        &["ls-tree", "-z", "--end-of-options", rev]
    };
    let stdout = run_git_with_paths(git_root, args, &[git_rel])?;
    Ok(stdout.split('\0').filter(|e| !e.is_empty()).any(|entry| {
        entry.split_once('\t').is_some_and(|(meta, path)| {
            paths_equal_platform(&normalize_rel_path(path), git_rel)
                && meta.split_whitespace().next() == Some("120000")
        })
    }))
}

pub(super) fn git_merge_base(git_root: &Path, left: &str, right: &str) -> Result<Option<String>> {
    let output = git_command(git_root)
        .args(["merge-base", "--end-of-options", left, right])
        .output()
        .context("failed to run git merge-base")?;
    if output.status.success() {
        let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Ok((!trimmed.is_empty()).then_some(trimmed));
    }
    if output.status.code() == Some(1) && output.stderr.is_empty() {
        return Ok(None);
    }
    bail!(
        "git merge-base {left} {right} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    )
}

pub(super) fn list_git_untracked_files(
    git_root: &Path,
    scan_relative: &str,
) -> Result<Vec<String>> {
    let untracked = run_git_scoped(
        git_root,
        &["ls-files", "-z", "--others", "--exclude-standard"],
        scan_relative,
    )?;
    Ok(untracked
        .split('\0')
        .filter(|e| !e.is_empty())
        .map(str::to_owned)
        .collect())
}

pub(super) fn run_git_scoped(
    git_root: &Path,
    args: &[&str],
    scan_relative: &str,
) -> Result<String> {
    let paths: &[&str] = if scan_relative.is_empty() {
        &[]
    } else {
        &[scan_relative]
    };
    run_git_with_paths(git_root, args, paths)
}

pub(super) fn run_git_with_paths(git_root: &Path, args: &[&str], paths: &[&str]) -> Result<String> {
    let mut command = git_command(git_root);
    command
        .args([
            "-c",
            "core.quotepath=false",
            "-c",
            "diff.external=",
            "-c",
            "diff.noprefix=false",
            "-c",
            "diff.mnemonicPrefix=false",
            "-c",
            "diff.submodule=short",
        ])
        .args(args);
    if !paths.is_empty() {
        command.arg("--").args(paths);
    }
    let output = command.output().context("failed to run git")?;
    if !output.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(super) struct DriftedGitEntry {
    pub(super) target_path: String,
    pub(super) is_regular_blob: bool,
}

pub(super) fn list_git_drifted_entries(
    git_root: &Path,
    scan_relative: &str,
    rev: &str,
) -> Result<Vec<DriftedGitEntry>> {
    let mut diff_args = vec![
        "diff",
        "--raw",
        "-z",
        "--no-renames",
        "--ignore-submodules=all",
    ];
    if !rev.is_empty() {
        diff_args.extend(["--end-of-options", rev]);
    }
    let drifted = run_git_scoped(git_root, &diff_args, scan_relative)?;
    let mut entries = Vec::new();
    let mut tokens = drifted.split('\0');
    while let Some(meta) = tokens.next() {
        if meta.is_empty() {
            continue;
        }
        let Some(path) = tokens.next() else {
            break;
        };
        let Some(body) = meta.strip_prefix(':') else {
            continue;
        };
        let mut fields = body.split_whitespace();
        let (src_mode, dst_mode) = (
            fields.next().unwrap_or_default(),
            fields.next().unwrap_or_default(),
        );
        let status = fields.nth(2).unwrap_or_default();
        let target_path = if status.starts_with(['R', 'C']) {
            tokens.next().unwrap_or(path)
        } else {
            path
        };
        if src_mode == "160000" || dst_mode == "160000" {
            continue;
        }
        entries.push(DriftedGitEntry {
            target_path: target_path.to_owned(),
            is_regular_blob: matches!(src_mode, "100644" | "100755"),
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestGitRepo;

    #[test]
    fn git_helpers_fail_closed_and_batch_read_blobs() {
        let repo = TestGitRepo::new("git-paths");
        let non_git = TestGitRepo::temp_dir("git-paths-nongit");

        assert!(!git_has_head(&repo.dir).unwrap());
        assert_eq!(git_object_type(&repo.dir, "HEAD:missing.rs").unwrap(), None);
        assert!(git_has_head(&non_git).is_err());
        assert!(git_object_type(&non_git, "HEAD:missing.rs").is_err());
        assert!(
            try_resolve_git_root(Path::new("Cargo.toml"))
                .unwrap()
                .is_some()
        );

        repo.git(&["config", "status.showUntrackedFiles", "no"]);
        let bin = vec![0x00, 0x01, 0xff, b'\n', 0x02];
        repo.write("src/a.rs", "pub fn a() {}\n");
        repo.write("src/empty.rs", "");
        repo.write("src/bin.dat", &bin);
        repo.write("sub/nested.rs", "pub fn n() {}\n");
        assert!(git_status_porcelain(&repo.dir).unwrap().contains("src/"));
        repo.commit_all("init");

        let specs: Vec<String> = [
            "HEAD:src/a.rs",
            "HEAD:missing.rs",
            "HEAD:sub",
            "HEAD",
            "HEAD:src/empty.rs",
            "HEAD:src/bin.dat",
        ]
        .into_iter()
        .map(Into::into)
        .collect();
        let res = git_cat_file_batch_blobs(&repo.dir, &specs).unwrap();
        assert_eq!(res[0].as_deref(), Some(b"pub fn a() {}\n".as_slice()));
        assert_eq!((&res[1], &res[2], &res[3]), (&None, &None, &None));
        assert_eq!(res[4].as_deref(), Some(b"".as_slice()));
        assert_eq!(res[5].as_deref(), Some(bin.as_slice()));
        assert!(git_cat_file_batch_blobs(&non_git, &["HEAD:src/a.rs".into()]).is_err());
        let _ = std::fs::remove_dir_all(&non_git);
    }
}
