use std::io::{BufRead, BufReader, BufWriter, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use reforge_engine::api::{
    is_test_path, normalize_lookup_path, resolve_scan_root, strip_root_prefix,
    strip_verbatim_prefix,
};

use crate::CONFIG_NAME;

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

pub(crate) fn strip_base_prefix(path: &Path, base: &Path) -> Option<String> {
    strip_root_prefix(path, base).map(|rel| normalize_rel_path(&rel.to_string_lossy()))
}

pub(in crate::check) fn ancestor_config_paths(start_dir: &Path, git_root: &Path) -> Vec<PathBuf> {
    let (root, start) = (
        resolve_best_effort(git_root),
        resolve_best_effort(start_dir),
    );
    if strip_base_prefix(&start, &root).is_none() {
        return Vec::new();
    }
    let mut paths = Vec::new();
    let mut current = start.as_path();
    loop {
        paths.push(current.join(CONFIG_NAME));
        if strip_base_prefix(current, &root).is_none_or(|rel| rel.is_empty()) {
            break;
        }
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent;
    }
    paths
}

pub(super) fn normalize_explicit_path(
    canonical_root: &Path,
    raw: &Path,
    git_context: Option<(&Path, &str, bool)>,
) -> Result<String> {
    let cwd = std::env::current_dir().context("failed to read current directory")?;
    let cwd = resolve_scan_root(&cwd).unwrap_or_else(|_| strip_verbatim_prefix(&cwd));
    normalize_explicit_path_from(canonical_root, &cwd, raw, git_context)
}

fn normalize_explicit_path_from(
    canonical_root: &Path,
    cwd: &Path,
    raw: &Path,
    git_context: Option<(&Path, &str, bool)>,
) -> Result<String> {
    let (root, cwd) = (
        strip_verbatim_prefix(canonical_root),
        strip_verbatim_prefix(cwd),
    );
    let candidates = if raw.is_absolute() {
        vec![raw.to_path_buf()]
    } else {
        vec![cwd.join(raw), root.join(raw)]
    };
    let in_root: Vec<(PathBuf, String)> = candidates
        .iter()
        .filter_map(|c| {
            let resolved = resolve_best_effort(c);
            strip_base_prefix(&resolved, &root).map(|rel| (resolved, rel))
        })
        .collect();
    if in_root.is_empty() {
        bail!(
            "explicit path {} is outside target root {}; pass a path under the checked root",
            raw.display(),
            root.display()
        );
    }
    if let Some((_, rel)) = in_root.iter().find(|(resolved, _)| resolved.exists()) {
        return Ok(rel.clone());
    }
    if let Some((git_root, scan_relative, has_head)) = git_context {
        for (_, rel) in &in_root {
            let git_rel = join_scan_relative(scan_relative, rel);
            if (has_head && git_object_type(git_root, &format!("HEAD:{git_rel}"))?.is_some())
                || git_object_type(git_root, &format!(":{git_rel}"))?.is_some()
            {
                return Ok(rel.clone());
            }
        }
    }
    Ok(in_root[0].1.clone())
}

pub(super) fn unquote_git_path(raw: &str) -> String {
    let raw = raw.strip_suffix('\r').unwrap_or(raw);
    let Some(inner) = raw
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .map(str::as_bytes)
    else {
        return raw.to_string();
    };
    let (mut out, mut idx) = (Vec::with_capacity(inner.len()), 0);
    while idx < inner.len() {
        if inner[idx] != b'\\' {
            out.push(inner[idx]);
            idx += 1;
            continue;
        }
        idx += 1;
        if idx >= inner.len() {
            out.push(b'\\');
            break;
        }
        if idx + 2 < inner.len()
            && inner[idx..idx + 3]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            out.push(
                ((inner[idx] - b'0') << 6)
                    | ((inner[idx + 1] - b'0') << 3)
                    | (inner[idx + 2] - b'0'),
            );
            idx += 3;
            continue;
        }
        let escaped = match inner[idx] {
            b'a' => Some(0x07),
            b'b' => Some(0x08),
            b'f' => Some(0x0C),
            b'n' => Some(b'\n'),
            b'r' => Some(b'\r'),
            b't' => Some(b'\t'),
            b'v' => Some(0x0B),
            b'"' => Some(b'"'),
            b'\\' => Some(b'\\'),
            _ => None,
        };
        if let Some(byte) = escaped {
            out.push(byte);
        } else {
            out.extend_from_slice(&[b'\\', inner[idx]]);
        }
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(in crate::check) fn normalize_rel_path(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    while let Some(stripped) = normalized.strip_prefix("./") {
        normalized = stripped.to_string();
    }
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
}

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

pub(in crate::check) fn is_test_or_fixture_path(rel_path: &str) -> bool {
    is_test_path(Path::new(rel_path))
        || rel_path
            .split(['/', '\\'])
            .any(|seg| seg.eq_ignore_ascii_case("fixtures") || seg.eq_ignore_ascii_case("testdata"))
}

pub(in crate::check) fn paths_equal_platform(a: &str, b: &str) -> bool {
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

pub(super) fn decode_text_bytes(bytes: &[u8]) -> Option<String> {
    reforge_engine::api::decode_source_bytes(bytes).filter(|t| !t.contains('\0'))
}

pub(super) fn read_file_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("failed to read {}", path.display())),
    }
}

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
    let output = git_command(crate::dir_of_path(target))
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
    Ok(Some(
        resolve_scan_root(&raw).unwrap_or_else(|_| strip_verbatim_prefix(&raw)),
    ))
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
    let output = git_command(git_root)
        .args([
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain",
            "--untracked-files=normal",
        ])
        .output()
        .context("failed to run git status")?;
    if !output.status.success() {
        bail!(
            "git status --porcelain failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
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
        results[idx] = git_show_single_blob(git_root, &specs[idx])?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unquote_strip_decode_and_classify_paths() {
        assert_eq!(unquote_git_path(r#""caf\303\251.py""#), "café.py");
        assert_eq!(
            unquote_git_path(r#""b/dir\tname/\"quoted\"\\file.rs""#),
            "b/dir\tname/\"quoted\"\\file.rs"
        );
        assert_eq!(unquote_git_path("src/trail .py\r"), "src/trail .py");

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

        assert!(is_test_or_fixture_path("pkg/Fixtures/case.rs"));
        assert!(is_test_or_fixture_path(r"pkg\TestData\sample.py"));
        assert!(!is_test_or_fixture_path("src/fixture.rs"));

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

    #[test]
    fn git_helpers_fail_closed_and_batch_read_blobs() {
        let repo = super::super::TestGitRepo::new("git-paths");
        let non_git = super::super::TestGitRepo::temp_dir("git-paths-nongit");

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

    #[test]
    fn normalize_explicit_path_resolves_root_relative_and_deleted_git_blobs_from_subdir() {
        let repo = super::super::TestGitRepo::new("norm-subdir");
        let subpkg = repo.dir.join("subpkg");
        std::fs::create_dir_all(&subpkg).unwrap();
        repo.write("src/target.py", "x = 1\n");
        repo.write("src/deleted.py", "y = 2\n");
        repo.commit_all("init");
        std::fs::remove_file(repo.dir.join("src/deleted.py")).unwrap();

        let root = resolve_scan_root(&repo.dir).unwrap();
        let sub = resolve_scan_root(&subpkg).unwrap();
        for p in ["src/target.py", "src/deleted.py"] {
            assert_eq!(
                normalize_explicit_path_from(&root, &sub, Path::new(p), Some((&root, "", true)))
                    .unwrap(),
                p
            );
        }
    }
}
