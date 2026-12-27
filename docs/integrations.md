# Agent & CI integrations

Reforge ships native plugin manifests, agent skills, Stop hooks, and an official GitHub Action so coding agents and pull requests get repository-scale evidence automatically—offline, deterministically, and without weakening Reforge's fail-closed contracts.

| Target | Manifest / config in repo | Automatic guardrail | Release installer (`--agent`) | Checkout installer (`--agent`) |
| --- | --- | --- | --- | --- |
| **Antigravity (`agy`)** | `.antigravity-plugin/plugin.json`, `hooks.json` | `Stop` hook (`hooks/reforge-agy-stop.sh`, Windows: `hooks/reforge-stop.ps1`) | `--agent agy` | `--agent agy` |
| **Claude Code (`claude`)** | `.claude-plugin/plugin.json`, `.claude-plugin/marketplace.json`, `hooks/hooks.json` | `Stop` hook (`hooks/reforge-claude-stop.sh`, Windows: `hooks/reforge-stop.ps1`) | `--agent claude` | `--agent claude` |
| **OpenAI Codex (`codex`)** | `.codex-plugin/plugin.json`, `.codex-plugin/bundle.json` | Bundled `reforge-analyze` skill + investigator agent | `--agent codex` (default) | `--agent codex` (default) |
| **DeepSeek Harness (`dsh`)** | `integrations/dsh/cordis.patch.yml` | `@deepseek-ai/dsh-hooks-claude-code` Cordis snippet (`hooks/hooks.json`) | `--agent dsh` | `--agent dsh` |
| **GitHub Actions** | `action.yml` (`uses: LyleMi/Reforge@v0.4.0`) | PR `check` / `analyze` + `$GITHUB_STEP_SUMMARY` | — | See [GitHub Action](github-action.md) |

Additional portable instruction/skill targets supported by `scripts/install-agent-workflow.{sh,ps1}`: `gemini`, `opencode`, `codebuddy`, `cursor`, `generic`, and `all` (which includes `agy` and `dsh`).

## Quick install (release binary + skill)

The verified release installers download the platform binary, verify `SHA256SUMS` and `reforge --version`, install `reforge` atomically, and place the `reforge-analyze` skill into your chosen agent (`codex` default, `claude`, `agy`, `dsh`, or `all`):

```sh
# Linux / macOS — replace `agy` with `claude`, `codex`, `dsh`, or `all`
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/v0.4.0/scripts/install.sh | sh -s -- --version v0.4.0 --agent agy
```

```powershell
# Windows x86_64 — replace `agy` with `claude`, `codex`, `dsh`, or `all`
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/LyleMi/Reforge/v0.4.0/scripts/install.ps1))) -Version v0.4.0 -Agent agy
```

Skill destinations (with environment overrides):

- `codex`: `${CODEX_HOME:-~/.codex}/skills/reforge-analyze/` (`SKILL.md` + `agents/*`)
- `claude`: `${CLAUDE_HOME:-~/.claude}/skills/reforge-analyze/SKILL.md`
- `agy`: `${AGY_CONFIG_HOME:-~/.gemini/config}/skills/reforge-analyze/SKILL.md`
- `dsh`: `${DSH_HOME:-~/.dsh}/skills/reforge-analyze/SKILL.md`
- `all`: installs to all four destinations.

Pass `--skip-skill` / `-SkipSkill` to install only the binary.

## Antigravity (`agy`)

Reforge ships an Antigravity-native plugin layout at the repository root:

- `.antigravity-plugin/plugin.json`: plugin metadata (`name: "reforge"`, version synced with CLI `0.4.0`).
- `hooks.json`: root hook registry (`"reforge-check"`) wiring a flat `"Stop"` handler to `sh "${PLUGIN_ROOT:-.}/hooks/reforge-agy-stop.sh"` (and `scripts/install-agent-workflow.ps1` wires the installed plugin's `hooks.json` to `hooks/reforge-stop.ps1 -Agent agy` natively on Windows).
- `hooks/reforge-agy-stop.sh` (Unix) and `hooks/reforge-stop.ps1` (native Windows PowerShell): read Antigravity's camelCase stdin payload (`cwd`, `continuationActive`, `terminationReason`), run `reforge check` on dirty git changes, and emit strict protojson (`{}` or `{"decision": "continue", "reason": "..."}`). Both short-circuit safely (`{}`) when `continuationActive` is `true`, when `terminationReason` is not `"NO_TOOL_CALL"`, when `reforge` is not on `PATH`, or when there are no changed files—so they never loop. On Windows without POSIX `sh`, invoke `powershell -NoProfile -ExecutionPolicy Bypass -File hooks/reforge-stop.ps1 -Agent agy` (or omit `-Agent` to auto-detect from stdin JSON).

Install from a Reforge checkout (pass `--skip-cli` / `-SkipCli` if `reforge` is already installed; override global root with `AGY_CONFIG_HOME` or `--root-dir` / `-RootDir`):

```sh
# Global plugin (${AGY_CONFIG_HOME:-~/.gemini/config}/plugins/reforge)
scripts/install-agent-workflow.sh --agent agy --skip-cli

# Global skills only (${AGY_CONFIG_HOME:-~/.gemini/config}/skills/reforge-analyze)
scripts/install-agent-workflow.sh --agent agy --skills-only --skip-cli

# Project-local plugin (<DIR>/.agents/plugins/reforge)
scripts/install-agent-workflow.sh --agent agy --project-dir /path/to/repo --skip-cli

# Project-local skills + AGENTS.md (<DIR>/.agents/skills/reforge-analyze + <DIR>/AGENTS.md)
scripts/install-agent-workflow.sh --agent agy --project-dir /path/to/repo --skills-only --skip-cli
```

```powershell
scripts\install-agent-workflow.ps1 -Agent agy -SkipCli
scripts\install-agent-workflow.ps1 -Agent agy -ProjectDir C:\path\to\repo -SkipCli
```

The installed plugin bundle contains `plugin.json`, `hooks.json`, `hooks/reforge-agy-stop.sh`, `hooks/reforge-stop.ps1`, `rules/AGENTS.md`, and `skills/reforge-analyze/SKILL.md` (plus `reforge-plan`, `reforge-apply`, and `reforge-verify` when `--with-guard` / `-WithGuard` is passed).

## Claude Code (`claude`)

Reforge ships both a native Claude Code plugin/marketplace layout and portable instructions + skills:

- `.claude-plugin/plugin.json` and `.claude-plugin/marketplace.json`: native Claude Code plugin manifest (`name: "reforge"`, `version: "0.4.0"`, marketplace `source: "./"`).
- `hooks/hooks.json`: plugin `Stop` hook invoking `${CLAUDE_PLUGIN_ROOT}/hooks/reforge-claude-stop.sh` (and `scripts/install-agent-workflow.ps1` wires the installed plugin's `hooks/hooks.json` to `${CLAUDE_PLUGIN_ROOT}/hooks/reforge-stop.ps1 -Agent claude` natively on Windows).
- `hooks/reforge-claude-stop.sh` (Unix) and `hooks/reforge-stop.ps1` (native Windows PowerShell): respect the `stop_hook_active` loop guard, skip cleanly when `reforge` is unavailable or no git changes exist, and run `reforge check` on dirty edits (emitting `{"decision": "block", "reason": "..."}` on findings). On Windows without POSIX `sh`, invoke `powershell -NoProfile -ExecutionPolicy Bypass -File hooks/reforge-stop.ps1 -Agent claude` (or omit `-Agent` to auto-detect from the stdin JSON payload); the checkout installers bundle `hooks/reforge-stop.ps1` alongside `hooks/reforge-claude-stop.sh`.

Install globally, per-repository, or as a staged plugin bundle from a Reforge checkout:

```sh
# Global (${CLAUDE_HOME:-~/.claude}/CLAUDE.md and skills/reforge-analyze)
scripts/install-agent-workflow.sh --agent claude --skip-cli

# Project-local (<DIR>/CLAUDE.md and <DIR>/.claude/skills/reforge-analyze)
scripts/install-agent-workflow.sh --agent claude --project-dir /path/to/repo --skip-cli

# Stage a standalone Claude Code plugin bundle (manifest, hooks, and skills)
scripts/install-agent-workflow.sh --agent claude --plugin-dir /path/to/claude-plugin/reforge --skip-cli
```

```powershell
scripts\install-agent-workflow.ps1 -Agent claude -SkipCli
scripts\install-agent-workflow.ps1 -Agent claude -ProjectDir C:\path\to\repo -SkipCli
scripts\install-agent-workflow.ps1 -Agent claude -PluginDir C:\path\to\claude-plugin\reforge -SkipCli
```

## DeepSeek Harness (`dsh`)

Reforge supports DeepSeek Harness skill discovery (`.dsh/skills`, `~/.dsh/skills`, and cross-agent `.agents/skills`) and ships `integrations/dsh/cordis.patch.yml`—a Cordis `- insert:` snippet for `@deepseek-ai/dsh-hooks-claude-code` referencing `hooks/hooks.json` so DSH can run Reforge's Stop hook without duplicating logic.

Install globally or per-repository from a Reforge checkout (existing `cordis.patch.yml` files are never clobbered; the installer writes `cordis.patch.reforge.yml` to merge manually):

```sh
# Global (${DSH_HOME:-~/.dsh}/{skills/reforge-analyze, AGENTS.md, cordis.patch.reforge.yml})
scripts/install-agent-workflow.sh --agent dsh --skip-cli

# Project-local (<DIR>/.dsh/skills/reforge-analyze, <DIR>/AGENTS.md, <DIR>/.dsh/cordis.patch.reforge.yml)
scripts/install-agent-workflow.sh --agent dsh --project-dir /path/to/repo --skip-cli
```

```powershell
scripts\install-agent-workflow.ps1 -Agent dsh -SkipCli
scripts\install-agent-workflow.ps1 -Agent dsh -ProjectDir C:\path\to\repo -SkipCli
```

## OpenAI Codex (`codex`)

Reforge ships `.codex-plugin/plugin.json`, `.codex-plugin/bundle.json`, the `reforge-analyze` skill, and the `reforge-investigator` custom agent (`tools/reforge-workflow/agents/reforge-investigator.toml`).

```sh
# Global Codex plugin (${CODEX_HOME:-~/.codex}/plugins/reforge)
scripts/install-agent-workflow.sh --agent codex --skip-cli

# Global skills + investigator without plugin manifest
scripts/install-agent-workflow.sh --agent codex --skills-only --skip-cli

# Project-local (<DIR>/AGENTS.md and <DIR>/.agents/skills/reforge-analyze)
scripts/install-agent-workflow.sh --agent codex --project-dir /path/to/repo --skip-cli
```

```powershell
scripts\install-agent-workflow.ps1 -Agent codex -SkipCli
scripts\install-agent-workflow.ps1 -Agent codex -ProjectDir C:\path\to\repo -SkipCli
```

## GitHub Actions

Use the official composite action `LyleMi/Reforge@v0.4.0` to run diff-scoped structural and anti-gaming checks on pull requests, or full-repository SARIF/HTML/baseline gates:

```yaml
name: Reforge Check

on:
  pull_request:

jobs:
  reforge:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
      - uses: LyleMi/Reforge@v0.4.0
        with:
          mode: check
```

See [GitHub Action](github-action.md) for [SARIF & Code Scanning upload](github-action.md#full-analysis-with-sarif-and-github-code-scanning), [HTML report artifact publishing](github-action.md#standalone-html-report-artifact), [baseline & acceptance gating](github-action.md#baseline-and-acceptance-gating), and the full [inputs](github-action.md#inputs) and [outputs](github-action.md#outputs) reference.

## Hook safety & contract guarantees

- **No silent gaming:** Distributed skills and Stop hooks instruct agents never to suppress warnings via bare waivers, threshold weakening, line-golfing, trivial pass-through wrappers, or weakened tests—and `reforge check` enforces config-tampering, test-weakening, and coverage-regression guards automatically.
- **Fail-open on missing tool, fail-closed on regressions:** Stop hooks exit cleanly without blocking if `reforge` is absent or the working tree is clean, while guarding against infinite continuation loops.
- **Cross-platform Stop hook parity:** Unix shell hooks (`hooks/reforge-agy-stop.sh`, `hooks/reforge-claude-stop.sh`) and the native Windows PowerShell Stop hook (`hooks/reforge-stop.ps1`, supporting `-Agent agy|claude` or stdin JSON auto-detection) share the same loop guards, fail-open behavior on missing `reforge`/clean worktrees, and RFC 8259 JSON output escaping.
- **Version-checked skills:** Distributed skills pin CLI `0.4.0`, report schema `27`, and artifact schema `6` so agents stop instead of misinterpreting a mismatched CLI. For the optional Artifact v6 approval workflow, see [Diff Check & Agent Workflows](agent-workflows.md).
