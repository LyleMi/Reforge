# Agent & CI integrations

Reforge ships native plugin manifests, agent skills, native cross-platform Stop hooks (`reforge hook stop`), and an official GitHub Action so coding agents and pull requests get repository-scale evidence automatically—offline, deterministically, and without shell/AWK/Python wrapper sprawl.

| Target | Manifest / config in repo | Automatic guardrail | Release installer (`--agent`) | Checkout installer (`--agent`) |
| --- | --- | --- | --- | --- |
| **Antigravity (`agy`)** | `.antigravity-plugin/plugin.json`, `hooks.json` | Native `reforge hook stop --agent agy` | `--agent agy` | `--agent agy` |
| **Claude Code (`claude`)** | `.claude-plugin/plugin.json`, `.claude-plugin/marketplace.json`, `hooks/hooks.json` | Native `reforge hook stop --agent claude` | `--agent claude` | `--agent claude` |
| **OpenAI Codex (`codex`)** | `.codex-plugin/plugin.json`, `.codex-plugin/bundle.json` | Bundled `reforge-analyze` skill | `--agent codex` (default) | `--agent codex` (default) |
| **DeepSeek Harness (`dsh`)** | `integrations/dsh/cordis.patch.yml`, `hooks/dsh-hooks.json` | Native `reforge hook stop --agent dsh` via `@deepseek-ai/dsh-hooks-claude-code` | `--agent dsh` | `--agent dsh` |
| **GitHub Actions** | `action.yml` (`uses: LyleMi/Reforge@v0.5.0`) | PR `check` / `analyze` + native `reforge summary` | — | See [GitHub Action](github-action.md) |

Additional portable instruction/skill targets supported by `scripts/install-agent-workflow.{sh,ps1}`: `gemini`, `opencode`, `codebuddy`, `cursor`, `generic`, and `all`.

## Quick install (release binary + skill)

The verified release installers download the platform binary (Linux `x86_64`/`aarch64`, macOS `x86_64`/`aarch64`, Windows `x86_64`), verify `SHA256SUMS` and `reforge --version`, install `reforge` atomically, and place the `reforge-analyze` skill into your chosen agent (`codex` default, `claude`, `agy`, `dsh`, or `all`):

```sh
# Linux / macOS — replace `agy` with `claude`, `codex`, `dsh`, or `all`
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/v0.5.0/scripts/install.sh | sh -s -- --version v0.5.0 --agent agy
```

```powershell
# Windows x86_64 — replace `agy` with `claude`, `codex`, `dsh`, or `all`
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/LyleMi/Reforge/v0.5.0/scripts/install.ps1))) -Version v0.5.0 -Agent agy
```

Skill destinations (with environment overrides):

- `codex`: `${CODEX_HOME:-~/.codex}/skills/reforge-analyze/` (`SKILL.md` + `agents/*`)
- `claude`: `${CLAUDE_HOME:-~/.claude}/skills/reforge-analyze/SKILL.md`
- `agy`: `${AGY_CONFIG_HOME:-~/.gemini/config}/skills/reforge-analyze/SKILL.md`
- `dsh`: `${DSH_HOME:-~/.dsh}/skills/reforge-analyze/SKILL.md`
- `all`: installs to all four destinations.

Pass `--skip-skill` / `-SkipSkill` to install only the binary.

## Non-destructive instruction installs

When `scripts/install-agent-workflow.{sh,ps1}` updates `CLAUDE.md`, `GEMINI.md`, `AGENTS.md`, or `CODEBUDDY.md`, it **never overwrites** your existing instructions. Instead, it atomically upserts a fenced managed block (`<!-- reforge:start -->` ... `<!-- reforge:end -->`), preserving all user content before and after the block verbatim across installs and `--force` updates.

## Antigravity (`agy`)

Reforge ships an Antigravity-native plugin layout at the repository root:

- `.antigravity-plugin/plugin.json`: plugin metadata (`name: "reforge"`, synced with CLI `0.5.0`).
- `hooks.json`: root hook registry (`"reforge-check"`) wiring `"Stop"` directly to `reforge hook stop --agent agy` — works natively on Windows, macOS, and Linux with no POSIX `sh` or PowerShell wrapper scripts.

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

## Claude Code (`claude`)

Reforge ships both a native Claude Code plugin/marketplace layout and portable instructions + skills:

- `.claude-plugin/plugin.json` and `.claude-plugin/marketplace.json`: native Claude Code plugin manifest (`name: "reforge"`, `version: "0.5.0"`, marketplace `source: "./"`).
- `hooks/hooks.json`: plugin `Stop` hook invoking `reforge hook stop --agent claude` directly on all platforms.

Install globally, per-repository, or as a staged plugin bundle from a Reforge checkout:

```sh
# Global (${CLAUDE_HOME:-~/.claude}/CLAUDE.md managed block and skills/reforge-analyze)
scripts/install-agent-workflow.sh --agent claude --skip-cli

# Project-local (<DIR>/CLAUDE.md managed block and <DIR>/.claude/skills/reforge-analyze)
scripts/install-agent-workflow.sh --agent claude --project-dir /path/to/repo --skip-cli

# Stage a standalone Claude Code plugin bundle (manifest, hooks/hooks.json, and skills)
scripts/install-agent-workflow.sh --agent claude --plugin-dir /path/to/claude-plugin/reforge --skip-cli
```

```powershell
scripts\install-agent-workflow.ps1 -Agent claude -SkipCli
scripts\install-agent-workflow.ps1 -Agent claude -ProjectDir C:\path\to\repo -SkipCli
scripts\install-agent-workflow.ps1 -Agent claude -PluginDir C:\path\to\claude-plugin\reforge -SkipCli
```

## DeepSeek Harness (`dsh`)

Reforge supports DeepSeek Harness skill discovery (`.dsh/skills`, `~/.dsh/skills`, and cross-agent `.agents/skills`) and ships `hooks/dsh-hooks.json` (`reforge hook stop --agent dsh`) plus `integrations/dsh/cordis.patch.yml` for `@deepseek-ai/dsh-hooks-claude-code`.

Installing `--agent dsh` stages `hooks/dsh-hooks.json` and writes `cordis.patch.reforge.yml` with the **actual resolved absolute path** substituted (never leaving placeholder paths and never clobbering an existing `cordis.patch.yml`):

```sh
# Global (${DSH_HOME:-~/.dsh}/{skills/reforge-analyze, hooks/dsh-hooks.json, AGENTS.md, cordis.patch.reforge.yml})
scripts/install-agent-workflow.sh --agent dsh --skip-cli

# Project-local (<DIR>/.dsh/{skills/reforge-analyze, hooks/dsh-hooks.json, cordis.patch.reforge.yml} + <DIR>/AGENTS.md)
scripts/install-agent-workflow.sh --agent dsh --project-dir /path/to/repo --skip-cli
```

```powershell
scripts\install-agent-workflow.ps1 -Agent dsh -SkipCli
scripts\install-agent-workflow.ps1 -Agent dsh -ProjectDir C:\path\to\repo -SkipCli
```

## OpenAI Codex (`codex`)

Reforge ships `.codex-plugin/plugin.json`, `.codex-plugin/bundle.json`, and the `reforge-analyze` skill:

```sh
# Global Codex plugin (${CODEX_HOME:-~/.codex}/plugins/reforge)
scripts/install-agent-workflow.sh --agent codex --skip-cli

# Global skills without plugin manifest
scripts/install-agent-workflow.sh --agent codex --skills-only --skip-cli

# Project-local (<DIR>/AGENTS.md managed block and <DIR>/.agents/skills/reforge-analyze)
scripts/install-agent-workflow.sh --agent codex --project-dir /path/to/repo --skip-cli
```

```powershell
scripts\install-agent-workflow.ps1 -Agent codex -SkipCli
scripts\install-agent-workflow.ps1 -Agent codex -ProjectDir C:\path\to\repo -SkipCli
```

## GitHub Actions

Use the official composite action `LyleMi/Reforge@v0.5.0` to run diff-scoped structural and anti-gaming checks on pull requests, or full-repository SARIF/HTML/baseline gates:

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
      - uses: LyleMi/Reforge@v0.5.0
        with:
          mode: check
```

See [GitHub Action](github-action.md) for [SARIF & Code Scanning upload](github-action.md#full-analysis-with-sarif-and-github-code-scanning), [HTML report artifact publishing](github-action.md#standalone-html-report-artifact), [baseline & acceptance gating](github-action.md#baseline-and-acceptance-gating), and the full [inputs](github-action.md#inputs) and [outputs](github-action.md#outputs) reference.

## Hook safety & contract guarantees

- **No silent gaming:** Distributed skills and Stop hooks instruct agents never to suppress warnings via bare waivers, threshold weakening, line-golfing, trivial pass-through wrappers, or weakened/deleted tests—and `reforge check` enforces config-tampering, test-weakening, and coverage-regression guards automatically.
- **Native cross-platform fail-closed Stop hook (`reforge hook stop`):** Parses stdin JSON via `serde_json`, enforces loop guards (`continuationActive` / `stop_hook_active`), passes on clean worktrees with valid config, and **fails closed** on BOTH `check` findings and broken/invalid `reforge.toml`. Set `REFORGE_STOP_HOOK_SKIP=1` only when explicitly bypassing a hook.
- **Version-checked skills:** Distributed skills pin CLI `0.5.0` and report schema `28` so agents stop instead of misinterpreting a mismatched CLI.
