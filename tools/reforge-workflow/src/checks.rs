use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::{CheckKind, CheckResult, ChecksArtifact, PlanArtifact};

pub(crate) fn evaluate(
    plan: &PlanArtifact,
    checks: &ChecksArtifact,
    failed: &mut Vec<String>,
    needs_input: &mut Vec<String>,
) {
    if !checks
        .checks
        .iter()
        .any(|check| check.kind == CheckKind::Test && check.success)
    {
        needs_input.push("a successful test check is required".into());
    }
    for required in &plan.required_checks {
        match checks
            .checks
            .iter()
            .rev()
            .find(|check| check.kind == required.kind)
        {
            None => needs_input.push(format!("required {:?} check is missing", required.kind)),
            Some(check) if !check.success => {
                failed.push(format!("required {:?} check failed", required.kind));
            }
            Some(_) => {}
        }
    }
}

fn spawn_pipe_reader<R: Read + Send + 'static>(
    pipe: Option<R>,
) -> std::thread::JoinHandle<std::io::Result<Vec<u8>>> {
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(mut reader) = pipe {
            reader.read_to_end(&mut buffer)?;
        }
        Ok(buffer)
    })
}

pub(crate) fn execute(
    kind: CheckKind,
    timeout_seconds: u64,
    command: &[String],
    root: &Path,
) -> Result<CheckResult> {
    let started = Instant::now();
    let mut child = Command::new(&command[0])
        .args(&command[1..])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to execute {}", command[0]))?;

    // Drain stdout and stderr concurrently so large output never deadlocks on full OS pipe buffers.
    let stdout_handle = spawn_pipe_reader(child.stdout.take());
    let stderr_handle = spawn_pipe_reader(child.stderr.take());

    let deadline = started + Duration::from_secs(timeout_seconds);
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            break child.wait()?;
        }
        std::thread::sleep(Duration::from_millis(25));
    };

    let stdout_bytes = stdout_handle
        .join()
        .map_err(|_| anyhow::anyhow!("stdout reader thread panicked"))??;
    let stderr_bytes = stderr_handle
        .join()
        .map_err(|_| anyhow::anyhow!("stderr reader thread panicked"))??;

    Ok(CheckResult {
        kind,
        command: command.to_vec(),
        success: status.success() && !timed_out,
        exit_code: status.code(),
        timed_out,
        duration_ms: started.elapsed().as_millis(),
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn sleep_command() -> Vec<String> {
        vec![
            "cmd".into(),
            "/C".into(),
            "ping -n 6 127.0.0.1 >nul".into(),
        ]
    }

    #[cfg(not(windows))]
    fn sleep_command() -> Vec<String> {
        vec!["sh".into(), "-c".into(), "sleep 2".into()]
    }

    #[cfg(windows)]
    fn large_output_command() -> Vec<String> {
        vec![
            "powershell".into(),
            "-NoProfile".into(),
            "-Command".into(),
            "[Console]::Out.Write('a' * 131072); [Console]::Error.Write('b' * 131072)".into(),
        ]
    }

    #[cfg(not(windows))]
    fn large_output_command() -> Vec<String> {
        vec![
            "sh".into(),
            "-c".into(),
            "dd if=/dev/zero bs=1024 count=128 2>/dev/null | tr '\\0' 'a'; dd if=/dev/zero bs=1024 count=128 2>/dev/null | tr '\\0' 'b' >&2".into(),
        ]
    }

    #[test]
    fn records_check_timeout() {
        let result = execute(CheckKind::Custom, 0, &sleep_command(), Path::new(".")).unwrap();
        assert!(result.timed_out);
        assert!(!result.success);
    }

    #[test]
    fn drains_large_stdout_and_stderr_without_deadlocking() {
        let result = execute(CheckKind::Custom, 30, &large_output_command(), Path::new(".")).unwrap();
        assert!(!result.timed_out, "large pipe output should not deadlock");
        assert!(result.success, "command failed: {}", result.stderr);
        assert_eq!(result.stdout.len(), 131_072);
        assert_eq!(result.stderr.len(), 131_072);
    }
}
