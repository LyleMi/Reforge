# Diff check & agent guardrails

Use `reforge check` as a fast diff-scoped guardrail in local git hooks, coding-agent Stop hooks (`reforge hook stop`), or CI pull requests. For native plugins, skills, and Stop hooks across Antigravity (`agy`), DeepSeek Harness (`dsh`), OpenAI Codex (`codex`), and Claude Code (`claude`), see [Agent & CI Integrations](integrations.md); for pull-request automation, see [GitHub Action](github-action.md).

## Diff check guards (`reforge check`)

- **Diff targets:** check working-tree changes (`reforge check .`), staged edits (`reforge check . --staged`), a git ref range (`reforge check . --diff main...HEAD`), or explicit paths (`reforge check . --files src/auth.ts`). `--diff` refs are passed after `--end-of-options` to prevent git flag injection.
- **Anti-gaming guards (fail-closed by default):**
  - `reforge.anti_gaming.config_tampering`: blocks weakening edits to `reforge.toml` — including **deleting `reforge.toml`**, **adding a weakening `reforge.toml`**, **weakening subdirectory `reforge.toml` files**, **gutting `[architecture]` layers/capabilities/ratchets in place**, relaxing thresholds/presets, disabling rules, or adding suppressions/ignores — even when `--files` omits `reforge.toml`. Opt out only after human review via `--allow-config-changes` (visibly recorded as `config_changes_allowed: true` in JSON, human, and `reforge summary` output).
  - `reforge.anti_gaming.test_weakening`: blocks added test skips/ignores (`@Disabled`, `@Ignore`, `[Fact(Skip =`, `test.todo(`, `test.only(`, `#[cfg(any())]`, `@pytest.mark.skip`), single-line or **multi-line vacuous assertions** (`assert!(\n true\n);`), **deleted or renamed-away test files** (`git rm` / `git mv`), and weakened assertions inside both standalone test files (`tests.rs`, `*_tests.rs`, `FooTest.java`, `FooTests.cs`, `FooSpec.scala`) and Rust inline `#[cfg(test)]` modules.
  - `reforge.anti_gaming.coverage_regression`: blocks baseline suppression growth or `unresolved_*` coverage limitation growth on modified analyses.
- **Advisory mode:** pass `--advisory` to report findings without exiting `1` (exit code `2` operational/config errors still fail closed).

## Architecture contracts & surface ratchets

Declare repository boundaries under `[architecture]` in `reforge.toml` (evaluated by `reforge.codebase.architecture_contract` and `reforge.architecture.surface_ratchet`):

```toml
[[architecture.layers]]
name = "domain-isolation"
from = ["src/domain/**"]
forbid-import = ["src/infra", "sqlx"]

[architecture.ratchets]
forbid-new-cli-flags = true       # flags added CLI flag declarations (Rust #[arg(long/short)]/Arg::new, argparse, click, typer, flag/cobra, yargs, .option)
forbid-new-env-vars = true        # flags added env reads (os.getenv, os.environ, process.env, std::env::var/var_os, os.Getenv, System.getenv, Environment.GetEnvironmentVariable)
forbid-new-compat-branches = true # flags added legacy/compat/fallback branches or functions
```

Surface ratchets evaluate unignored production code files in the diff scope (honoring `scope.ignore-paths` / `--ignore-path` and skipping single-line and `/* ... */` multi-line comments, string literals for env/branch checks, non-code extensions, and test files). Disabling an enabled ratchet or weakening any `[architecture]` layer/capability rule fires `reforge.anti_gaming.config_tampering` unless `--allow-config-changes` is passed after review.

## Native Stop hooks & summaries

- **Stop hooks (`reforge hook stop --agent <agy|claude|codex|dsh>`):** cross-platform native binary command that parses stdin JSON with `serde_json`, enforces loop guards (`continuationActive` / `stop_hook_active`), runs `reforge check` directly, and **fails closed** on findings (exit `1`), broken/invalid `reforge.toml` (exit `2`), malformed stdin JSON, or nonexistent target directories. Set `REFORGE_STOP_HOOK_SKIP=1` only as an explicit emergency bypass.
- **Step summaries (`reforge summary --input <json> --mode <check|analyze>`):** renders deterministic GitHub Step Summary Markdown disclosing findings, coverage receipts, limitations, suppressions, stale `unused_config_suppressions`, and `config_changes_allowed` notices.
- **Guardrail init (`reforge init --profile agent-guard`):** generates a `reforge.toml` with all 11 `stable` deterministic circuit-breaker, topology, contract, and anti-gaming guardrails so `reforge init` never downgrades `reforge check`; `--profile starter` writes the 4 core `stable` rules and `--profile full` writes all 11 rules.
