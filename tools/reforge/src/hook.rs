use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::Value;

use super::{check, validate_discovered_config, write_stdout_bytes};

const SKIP_ENV_VAR: &str = "REFORGE_STOP_HOOK_SKIP";
const MAX_REASON_LINES: usize = 25;
const TRUNCATION_NOTICE: &str = "... (truncated; run `reforge check` for full output)";
const FOOTER_NOTICE_PREFIXES: &[&str] = &[
    "Notice: ",
    "Coverage notice:",
    "Suppressions active:",
    "Stale suppressions (",
];

#[derive(Debug, Args)]
pub(super) struct HookCommand {
    #[command(subcommand)]
    command: HookSubcommand,
}

#[derive(Debug, Subcommand)]
enum HookSubcommand {
    /// Run Reforge diff-scoped guardrails as an agent Stop hook (fail-closed on findings and invalid config).
    Stop(HookStopCommand),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum HookAgent {
    Claude,
    Agy,
    Codex,
    Dsh,
}

#[derive(Debug, Args)]
struct HookStopCommand {
    /// Coding agent harness protocol to speak on stdin/stdout.
    #[arg(long, value_enum)]
    agent: HookAgent,
    /// Optional explicit workspace root (overrides `cwd` from stdin JSON payload).
    #[arg(long)]
    path: Option<PathBuf>,
}

pub(super) fn run(command: HookCommand) -> Result<()> {
    match command.command {
        HookSubcommand::Stop(stop) => run_stop(stop),
    }
}

fn run_stop(command: HookStopCommand) -> Result<()> {
    if std::env::var(SKIP_ENV_VAR)
        .ok()
        .is_some_and(|v| v.trim() == "1")
    {
        return emit_pass(command.agent);
    }
    let raw_stdin = read_optional_stdin()?;
    let targets = match resolve_hook_target(command.agent, command.path.as_deref(), &raw_stdin) {
        HookDecision::Skip => return emit_pass(command.agent),
        HookDecision::FailClosed(reason) => return emit_block(command.agent, &reason),
        HookDecision::Check(paths) => paths,
    };
    for target in &targets {
        if let Some(reason) = check_stop_target(target) {
            return emit_block(command.agent, &reason);
        }
    }
    emit_pass(command.agent)
}

fn check_stop_target(target: &Path) -> Option<String> {
    let git_root = match check::try_resolve_git_root(target) {
        Ok(Some(root)) => root,
        Ok(None) => return None,
        Err(err) => {
            return Some(format!(
                "Reforge diff check failed to inspect git repository (fail-closed): {err:#}"
            ));
        }
    };
    match check::git_status_porcelain(&git_root) {
        Ok(status) if status.trim().is_empty() => {
            return validate_discovered_config(None, target).err().map(|err| {
                format!("Reforge configuration error (fail-closed). Fix `reforge.toml` before finishing:\n{err:#}")
            });
        }
        Ok(_) => {}
        Err(err) => {
            return Some(format!(
                "Reforge diff check failed to read git status (fail-closed): {err:#}"
            ));
        }
    }
    match check::run_for_hook(target) {
        Ok(output) if output.is_clean() => None,
        Ok(output) => Some(format!(
            "Reforge diff check failed. Address the structural or anti-gaming findings below before finishing (do not add bare waivers, weaken reforge.toml, or weaken tests):\n{}",
            truncate_lines(&check::render_human(&output), MAX_REASON_LINES)
        )),
        Err(err) => Some(format!(
            "Reforge diff check failed to run (fail-closed). Fix the configuration or repository error below before finishing:\n{err:#}"
        )),
    }
}

enum HookDecision {
    Skip,
    FailClosed(String),
    Check(Vec<PathBuf>),
}

fn resolve_hook_target(
    agent: HookAgent,
    explicit_path: Option<&Path>,
    raw_stdin: &str,
) -> HookDecision {
    let trimmed = raw_stdin
        .strip_prefix('\u{feff}')
        .unwrap_or(raw_stdin)
        .trim();
    let parsed = if trimmed.is_empty() {
        None
    } else if let Some(obj) = serde_json::from_str::<Value>(trimmed)
        .ok()
        .and_then(|v| v.as_object().cloned())
    {
        Some(obj)
    } else {
        return HookDecision::FailClosed(
            "Reforge stop hook received malformed JSON payload on stdin (fail-closed).".into(),
        );
    };

    if parsed.as_ref().is_some_and(|obj| {
        is_truthy(obj.get("continuationActive"))
            || is_truthy(obj.get("stop_hook_active"))
            || (agent == HookAgent::Agy
                && obj
                    .get("terminationReason")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t != "NO_TOOL_CALL"))
    }) {
        return HookDecision::Skip;
    }

    if let Some(target) = explicit_path.map(Path::to_path_buf).or_else(|| {
        parsed
            .as_ref()
            .and_then(|o| o.get("cwd").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }) {
        return if target.is_dir() {
            HookDecision::Check(vec![target])
        } else {
            HookDecision::FailClosed(format!(
                "Reforge stop hook target directory `{}` does not exist or is not a directory (fail-closed).",
                target.display()
            ))
        };
    }

    if agent == HookAgent::Agy {
        resolve_agy_target(parsed.as_ref())
    } else {
        HookDecision::Check(vec![PathBuf::from(".")])
    }
}

fn resolve_agy_target(parsed: Option<&serde_json::Map<String, Value>>) -> HookDecision {
    let workspace_paths: Vec<PathBuf> = parsed
        .and_then(|o| o.get("workspacePaths").and_then(Value::as_array))
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect();
    if workspace_paths.is_empty() {
        return HookDecision::Skip;
    }
    let existing_dirs: Vec<PathBuf> = workspace_paths
        .iter()
        .filter(|p| p.is_dir())
        .cloned()
        .collect();
    if existing_dirs.is_empty() {
        return HookDecision::FailClosed(format!(
            "Reforge stop hook target directory `{}` does not exist (fail-closed).",
            workspace_paths[0].display()
        ));
    }
    let mut git_dirs = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for dir in &existing_dirs {
        match check::try_resolve_git_root(dir) {
            Ok(Some(_)) if seen.insert(check::resolve_best_effort(dir)) => {
                git_dirs.push(dir.clone())
            }
            Ok(_) => {}
            Err(err) => {
                return HookDecision::FailClosed(format!(
                    "Reforge stop hook failed to inspect git repository `{}` (fail-closed): {err:#}",
                    dir.display()
                ));
            }
        }
    }
    HookDecision::Check(if git_dirs.is_empty() {
        vec![existing_dirs[0].clone()]
    } else {
        git_dirs
    })
}

fn is_truthy(val: Option<&Value>) -> bool {
    match val {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.trim().eq_ignore_ascii_case("true"),
        _ => false,
    }
}

fn read_optional_stdin() -> Result<String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Ok(String::new());
    }
    let mut buf = Vec::new();
    stdin
        .lock()
        .read_to_end(&mut buf)
        .context("failed to read hook payload from stdin")?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn emit_pass(agent: HookAgent) -> Result<()> {
    if agent == HookAgent::Agy {
        write_stdout_bytes(b"{}\n")?;
    }
    Ok(())
}

fn emit_block(agent: HookAgent, reason: &str) -> Result<()> {
    let decision = if agent == HookAgent::Agy {
        "continue"
    } else {
        "block"
    };
    let mut line =
        serde_json::to_string(&serde_json::json!({ "decision": decision, "reason": reason }))?;
    line.push('\n');
    write_stdout_bytes(line.as_bytes())
}

fn truncate_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return text.to_string();
    }
    if max_lines == 0 {
        return String::new();
    }
    let mut out = Vec::with_capacity(max_lines);
    let footer_idx = lines
        .iter()
        .position(|line| FOOTER_NOTICE_PREFIXES.iter().any(|p| line.starts_with(p)))
        .filter(|&idx| idx > 0 && max_lines >= 4);
    if let Some(idx) = footer_idx {
        let footer = &lines[idx..];
        let head = max_lines
            .saturating_sub(footer.len() + 2)
            .max(5.min(idx).min(max_lines / 2).max(1))
            .min(idx);
        out.extend_from_slice(&lines[..head]);
        out.push(TRUNCATION_NOTICE);
        if head + 2 + footer.len() <= max_lines {
            out.push("");
            out.extend_from_slice(footer);
        } else {
            let rem = max_lines - out.len();
            if footer.len() <= rem {
                out.extend_from_slice(footer);
            } else {
                out.extend_from_slice(&footer[..rem.saturating_sub(1)]);
                out.push(TRUNCATION_NOTICE);
            }
        }
    } else {
        out.extend_from_slice(&lines[..max_lines - 1]);
        out.push(TRUNCATION_NOTICE);
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_loop_guards_bom_malformed_json_and_missing_dirs() {
        assert!(matches!(
            resolve_hook_target(
                HookAgent::Agy,
                None,
                "\u{feff}{\"continuationActive\":true,\"terminationReason\":\"NO_TOOL_CALL\"}"
            ),
            HookDecision::Skip
        ));
        assert!(matches!(
            resolve_hook_target(
                HookAgent::Agy,
                None,
                "{\"terminationReason\":\"USER_CANCELED\"}"
            ),
            HookDecision::Skip
        ));
        assert!(matches!(
            resolve_hook_target(HookAgent::Claude, None, "{\"stop_hook_active\":true}"),
            HookDecision::Skip
        ));
        assert!(matches!(
            resolve_hook_target(HookAgent::Claude, None, ""),
            HookDecision::Check(ref p) if p == &[PathBuf::from(".")]
        ));
        assert!(matches!(
            resolve_hook_target(HookAgent::Claude, None, "{bad"),
            HookDecision::FailClosed(_)
        ));
        assert!(matches!(
            resolve_hook_target(
                HookAgent::Claude,
                Some(Path::new("/nonexistent/reforge-dir")),
                ""
            ),
            HookDecision::FailClosed(_)
        ));
        assert!(matches!(
            resolve_hook_target(
                HookAgent::Claude,
                Some(Path::new(env!("CARGO_MANIFEST_PATH"))),
                ""
            ),
            HookDecision::FailClosed(_)
        ));
    }

    #[test]
    fn truncate_lines_preserves_footer_and_respects_bounds() {
        let mut lines: Vec<String> = (1..=30)
            .map(|i| format!("{i}. [rule] finding {i}"))
            .collect();
        lines.extend([
            "Coverage notice:".into(),
            "  - codebase: partial".into(),
            "Stale suppressions (1 unused):".into(),
            "  - src/old.rs".into(),
        ]);
        let truncated = truncate_lines(&lines.join("\n"), 15);
        assert!(truncated.lines().count() <= 15);
        assert!(
            truncated.contains(TRUNCATION_NOTICE)
                && truncated.contains("Coverage notice:")
                && truncated.contains("src/old.rs")
        );

        lines.extend((1..=25).map(|i| format!("  - stale_{i}.rs")));
        let long = lines.join("\n");
        for limit in [0, 1, 3, 4, 12, 25] {
            assert!(truncate_lines(&long, limit).lines().count() <= limit);
        }
    }

    #[test]
    fn resolve_agy_target_checks_all_git_repos_and_fails_closed_on_errors() {
        let base = crate::check::TestGitRepo::temp_dir("hook-agy");
        let (plain, r1, r2, broken) = (
            base.join("plain"),
            base.join("r1"),
            base.join("r2"),
            base.join("bad"),
        );
        std::fs::create_dir_all(&plain).unwrap();
        crate::check::TestGitRepo::init_at(&r1);
        crate::check::TestGitRepo::init_at(&r2);
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join(".git"), "invalid\n").unwrap();

        let multi = serde_json::json!({
            "terminationReason": "NO_TOOL_CALL",
            "workspacePaths": ["", plain.display().to_string(), r1.display().to_string(), r2.display().to_string(), r1.display().to_string()]
        }).to_string();
        assert!(
            matches!(resolve_hook_target(HookAgent::Agy, None, &multi), HookDecision::Check(ref p) if p == &[r1.clone(), r2.clone()])
        );

        std::fs::write(r2.join("reforge.toml"), "bad = [toml\n").unwrap();
        assert!(check_stop_target(&r1).is_none());
        assert!(check_stop_target(&r2).is_some_and(|m| m.contains("fail-closed")));

        let broken_payload = serde_json::json!({ "terminationReason": "NO_TOOL_CALL", "workspacePaths": [broken.display().to_string()] }).to_string();
        assert!(matches!(
            resolve_hook_target(HookAgent::Agy, None, &broken_payload),
            HookDecision::FailClosed(_)
        ));
        assert!(matches!(
            resolve_hook_target(HookAgent::Agy, None, "{\"workspacePaths\":[\"\"]}"),
            HookDecision::Skip
        ));
        assert!(matches!(
            resolve_hook_target(
                HookAgent::Agy,
                None,
                "{\"workspacePaths\":[\"/no/such/dir\"]}"
            ),
            HookDecision::FailClosed(_)
        ));
        let _ = std::fs::remove_dir_all(&base);
    }
}
