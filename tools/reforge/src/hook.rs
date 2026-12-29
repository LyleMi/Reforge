use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::Value;

use super::{check, load_config, validate_config, write_stdout_bytes};

const SKIP_ENV_VAR: &str = "REFORGE_STOP_HOOK_SKIP";
const MAX_REASON_LINES: usize = 25;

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
        .is_some_and(|val| val.trim() == "1")
    {
        return emit_pass(command.agent);
    }

    if let Some(explicit) = &command.path
        && !explicit.exists()
    {
        bail!("hook target path {} does not exist", explicit.display());
    }

    let raw_stdin = read_optional_stdin()?;
    let target = match resolve_hook_target(command.agent, command.path.as_deref(), &raw_stdin) {
        HookDecision::Skip => return emit_pass(command.agent),
        HookDecision::FailClosed(reason) => return emit_block(command.agent, &reason),
        HookDecision::Check(path) => path,
    };

    let git_root = match check::try_resolve_git_root(&target) {
        Ok(Some(root)) => root,
        Ok(None) => return emit_pass(command.agent),
        Err(err) => {
            return emit_block(
                command.agent,
                &format!(
                    "Reforge diff check failed to inspect git repository (fail-closed): {err:#}"
                ),
            );
        }
    };

    // Always validate reforge.toml (if present) even before checking git dirty status, so
    // corrupting reforge.toml can never fail open.
    if let Err(err) = load_config(None, &target).and_then(|(_, value)| validate_config(&value)) {
        return emit_block(
            command.agent,
            &format!(
                "Reforge configuration error (fail-closed). Fix `reforge.toml` before finishing:\n{err:#}"
            ),
        );
    }

    match check::git_status_porcelain(&git_root) {
        Ok(status) if status.trim().is_empty() => return emit_pass(command.agent),
        Ok(_) => {}
        Err(err) => {
            return emit_block(
                command.agent,
                &format!("Reforge diff check failed to read git status (fail-closed): {err:#}"),
            );
        }
    }

    match check::run_for_hook(&target) {
        Ok(output) => {
            if output.is_clean() {
                emit_pass(command.agent)
            } else {
                let human = check::render_human(&output);
                let summary = truncate_lines(&human, MAX_REASON_LINES);
                let reason = format!(
                    "Reforge diff check failed. Address the structural or anti-gaming findings below before finishing (do not add bare waivers, weaken reforge.toml, or weaken tests):\n{summary}"
                );
                emit_block(command.agent, &reason)
            }
        }
        Err(err) => {
            let reason = format!(
                "Reforge diff check failed to run (fail-closed). Fix the configuration or repository error below before finishing:\n{err:#}"
            );
            emit_block(command.agent, &reason)
        }
    }
}

enum HookDecision {
    Skip,
    FailClosed(String),
    Check(PathBuf),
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
    let parsed: Option<serde_json::Map<String, Value>> = if trimmed.is_empty() {
        None
    } else {
        match serde_json::from_str::<Value>(trimmed)
            .ok()
            .and_then(|v| v.as_object().cloned())
        {
            Some(obj) => Some(obj),
            None => {
                return HookDecision::FailClosed(
                    "Reforge stop hook received malformed JSON payload on stdin (fail-closed)."
                        .to_string(),
                );
            }
        }
    };

    if parsed
        .as_ref()
        .is_some_and(|obj| should_skip_loop(agent, obj))
    {
        return HookDecision::Skip;
    }
    if let Some(explicit) = explicit_path {
        return HookDecision::Check(explicit.to_path_buf());
    }
    match agent {
        HookAgent::Agy => resolve_agy_target(parsed.as_ref()),
        HookAgent::Claude | HookAgent::Codex | HookAgent::Dsh => {
            resolve_claude_target(parsed.as_ref())
        }
    }
}

fn should_skip_loop(agent: HookAgent, obj: &serde_json::Map<String, Value>) -> bool {
    if is_truthy(obj.get("continuationActive")) || is_truthy(obj.get("stop_hook_active")) {
        return true;
    }
    agent == HookAgent::Agy
        && obj
            .get("terminationReason")
            .and_then(Value::as_str)
            .is_some_and(|term| term != "NO_TOOL_CALL")
}

fn resolve_agy_target(parsed: Option<&serde_json::Map<String, Value>>) -> HookDecision {
    let Some(obj) = parsed else {
        return HookDecision::Skip;
    };
    let candidate = non_empty_str_field(obj, "cwd").or_else(|| {
        obj.get("workspacePaths")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    });
    match candidate.map(PathBuf::from) {
        Some(path) if path.is_dir() => HookDecision::Check(path),
        Some(path) => HookDecision::FailClosed(format!(
            "Reforge stop hook target directory `{}` does not exist (fail-closed).",
            path.display()
        )),
        None => HookDecision::Skip,
    }
}

fn resolve_claude_target(parsed: Option<&serde_json::Map<String, Value>>) -> HookDecision {
    if let Some(cwd) = parsed.and_then(|obj| non_empty_str_field(obj, "cwd")) {
        let path = PathBuf::from(cwd);
        return if path.is_dir() {
            HookDecision::Check(path)
        } else {
            HookDecision::FailClosed(format!(
                "Reforge stop hook target directory `{}` does not exist (fail-closed).",
                path.display()
            ))
        };
    }
    HookDecision::Check(PathBuf::from("."))
}

fn non_empty_str_field<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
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
    let decision = match agent {
        HookAgent::Agy => "continue",
        HookAgent::Claude | HookAgent::Codex | HookAgent::Dsh => "block",
    };
    let payload = serde_json::json!({
        "decision": decision,
        "reason": reason,
    });
    let mut line = serde_json::to_string(&payload)?;
    line.push('\n');
    write_stdout_bytes(line.as_bytes())
}

fn truncate_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return text.to_string();
    }
    let mut out = lines[..max_lines].join("\n");
    out.push_str("\n... (truncated; run `reforge check` for full output)");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_loop_guards_and_bom_payloads() {
        let bom_agy = "\u{feff}{\"continuationActive\":true,\"terminationReason\":\"NO_TOOL_CALL\",\"cwd\":\".\"}";
        assert!(matches!(
            resolve_hook_target(HookAgent::Agy, None, bom_agy),
            HookDecision::Skip
        ));

        let canceled_agy =
            "{\"continuationActive\":false,\"terminationReason\":\"USER_CANCELED\",\"cwd\":\".\"}";
        assert!(matches!(
            resolve_hook_target(HookAgent::Agy, None, canceled_agy),
            HookDecision::Skip
        ));

        let active_claude = "{\"stop_hook_active\":true,\"cwd\":\".\"}";
        assert!(matches!(
            resolve_hook_target(HookAgent::Claude, None, active_claude),
            HookDecision::Skip
        ));

        let empty_claude = "";
        assert!(matches!(
            resolve_hook_target(HookAgent::Claude, None, empty_claude),
            HookDecision::Check(ref p) if p == Path::new(".")
        ));

        let ws_agy = "{\"continuationActive\":false,\"terminationReason\":\"NO_TOOL_CALL\",\"cwd\":\"\",\"workspacePaths\":[\".\"]}";
        assert!(matches!(
            resolve_hook_target(HookAgent::Agy, None, ws_agy),
            HookDecision::Check(ref p) if p == Path::new(".")
        ));

        assert!(matches!(
            resolve_hook_target(HookAgent::Claude, None, "{not valid json"),
            HookDecision::FailClosed(_)
        ));
        assert!(matches!(
            resolve_hook_target(HookAgent::Agy, None, "{not valid json"),
            HookDecision::FailClosed(_)
        ));
        assert!(matches!(
            resolve_hook_target(
                HookAgent::Claude,
                None,
                "{\"cwd\":\"/nonexistent/reforge-hook-dir-xyz\"}"
            ),
            HookDecision::FailClosed(_)
        ));
    }
}
