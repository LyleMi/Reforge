# User guide

## Install

Release installers fetch the platform archive (Linux `x86_64`/`aarch64`, macOS `x86_64`/`aarch64`, Windows `x86_64`), verify `SHA256SUMS`, validate `reforge --version`, atomically replace the binary, and install the `reforge-analyze` skill (`--agent` / `-Agent`: `codex` default, `claude`, `agy`, `dsh`, or `all`; `--skip-skill` / `-SkipSkill` to omit) without mutating `PATH`:

```sh
# Linux / macOS (default: ${REFORGE_INSTALL_DIR:-$HOME/.local/bin})
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/main/scripts/install.sh | sh
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/v0.5.0/scripts/install.sh | sh -s -- --version v0.5.0 --bin-dir "$HOME/.local/bin" --agent codex
```

```powershell
# Windows x86_64 (default: %LOCALAPPDATA%\Reforge\bin)
$installer = Join-Path $env:TEMP "install-reforge.ps1"
irm https://raw.githubusercontent.com/LyleMi/Reforge/v0.5.0/scripts/install.ps1 -OutFile $installer
& $installer  # optional: -Version v0.5.0 -BinDir C:\Tools\Reforge -Agent codex
```

From crates.io or a source checkout:

```sh
cargo install reforge-cli --version 0.5.0 --locked
# Optional: enable 13 additional comment-cleanup-only Tree-sitter grammars (Swift, Dart, Lua, Scala, R, SQL, HTML, CSS, JSON/JSONC, YAML, TOML, C/C++)
cargo install reforge-cli --version 0.5.0 --locked --features extended-comments
```

For full coding-agent plugins, native Stop hooks (`reforge hook stop`), and CI workflows, see [Agent & CI Integrations](integrations.md) and [GitHub Action](github-action.md).

## Initialize & analyze

```sh
reforge init --profile agent-guard                             # default for `reforge init`: 13 stable deterministic guardrails (also: starter, full)
reforge analyze . --reproducible                               # Codebase analysis
reforge analyze . --output json --output-file report.json --reproducible
```

- **Profiles:** `agent-guard` (default for `reforge init`; `reforge check` without `reforge.toml` runs its 12 non-contract rules) enables all 13 `stable` deterministic circuit-breaker, topology, contract, and anti-gaming guardrails (zero `preview` heuristic noise for clean convergence in automated hooks/loops); `starter` (default for `reforge analyze` when `reforge.toml` or `[rules]` is omitted) enables 4 core `stable` rules; `full` adds the 19 `preview` advisories for deep manual audits.
- **Formats:** `--output human|html|json|sarif`, `--output-file PATH`, plus optional single-scan multi-format sidecars (`--json-output PATH`, `--sarif-output PATH`, `--html-output PATH`) to emit multiple formats from one workspace scan.
- **Step summary:** `reforge summary --input report.json --mode analyze|check` renders Markdown summaries with findings, coverage receipts, and suppression/stale-suppression disclosures.
- **Debug sidecars (opt-in):** `--metrics-output metrics.json`, `--diagnostics-output diagnostics.json`.
- **Inspect & override:** `reforge config {validate,show}`, `reforge rules --output json`, `--set key=value` (strictly validated TOML literals).
- **Comments:** `reforge comments pick . --candidates` and `reforge comments clean . --text '...' [--apply | --all --apply]` ([comments.md](comments.md)).
- **Exit codes:** `0` pass/clean, `1` findings or gate failure, `2` CLI usage error, invalid `reforge.toml`, missing files, or git/IO error.

## Diff checks, Stop hooks & architecture maps

```sh
# Diff-scoped structural review & anti-gaming guards (working tree, staged, ref range, or explicit files)
reforge check . --staged
reforge check . --diff main...HEAD --baseline reforge-baseline.json
reforge check . --files src/auth.ts --output json

# Native cross-platform coding-agent Stop hook (reads agent JSON from stdin, fails closed)
reforge hook stop --agent claude   # also: agy, codex, dsh

# Deterministic repository truth tables with coverage receipt (resources, routes, vocabularies, topology)
reforge map .                                 # Markdown summary
reforge map . --output json --output-file map.json
```

- `reforge check` evaluates changed files against repository-level rules and fails closed on config tampering (including deleted `reforge.toml` and in-place contract gutting; opt out with `--allow-config-changes` after human review), test weakening (including deleted test files, multi-line vacuous assertions, and Rust `#[cfg(test)]`), or coverage regressions; pass `--advisory` to report without exiting non-zero ([agent-workflows.md](agent-workflows.md), [integrations.md](integrations.md), [github-action.md](github-action.md)).
- `reforge map` exports a deterministic snapshot of observed workspace facts plus a coverage receipt for human review or agent context.

## Reading reports

- `issues` is the sole decision unit (Schema 28): each `Issue` pairs a typed `subject` with `evidence` (rule ID, measurements, locations). Reforge emits no health score, severity, priority, or defect probability.
- Inspect `coverage` (analysis status, per-language receipts, limitations, rule executions) and `suppression` (including `by_rule` and `unused_config_suppressions`) before interpreting zero Issues.

## Baselines and CI gates

Baselines require Schema 28 with matching producer name, identity scheme (`reforge-identity-v7`), and workspace identity (canonicalized git remote URL so SSH, HTTPS, and CI token clones match). Coverage, scope, config, policy, or rule-semantic shifts mark affected items `unknown` instead of `new`/`absent`.

```sh
reforge analyze . --output json --output-file current.json \
  --baseline reforge-baseline.json --gate new --reproducible
```

- `--gate new`: fails on `new`, `updated`, or `unknown` policy Issues.
- `--gate all`: fails on every current policy Issue.
- Thirteen deterministic core rules are `stable` and eligible for `rules.enforce` (`policy` Issues); the remaining 19 heuristic/drift/similarity rules stay `preview` (`advisory` Issues unless explicitly gated via `--gate-rule`). Invoking `--gate` with zero enforceable rules and no `--gate-rule` fails explicitly rather than passing silently.

### Explicit repository acceptance rules

Gate selected enabled preview rules via repeatable `--gate-rule <rule-id>` without altering `advisory`/`policy` kinds (reports write before returning gate failure):

```sh
reforge analyze . --output json --output-file current.json \
  --baseline reforge-baseline.json --gate new \
  --gate-rule reforge.codebase.similar_functions --reproducible
```

- `--gate all --gate-rule ...` rejects all current findings for selected rules; `--gate new --gate-rule ...` accepts `unchanged` findings and rejects `new`, `updated`, or `unknown` (including unprovable disappearances).
- Fails closed on missing/disabled selected rules, partial/unsupported rule coverage, empty scans, or unreviewed scope/ignore/suppression/semantic/config changes (normal source file adds/removes preserve scope fingerprints).

## Troubleshooting

- **Exit code `2` vs `1`:** exit `1` means findings or a gate violation were reported; exit `2` means invalid CLI flags, malformed `reforge.toml`, missing files, or a git/IO failure.
- **Partial coverage:** pass `--diagnostics-output diagnostics.json` (written even on gate failure; store outside scanned trees) for untruncated read/syntax failures and discovered/analyzed counts.
- **Stale suppressions:** check `suppression.unused_config_suppressions` in JSON/human/HTML/summary output and remove obsolete `[[suppressions]]` entries from `reforge.toml`.
- **Zero Issues:** verify `coverage`, enabled rules, and capability limitations before assuming clean code.
- **Incompatible baseline/report:** Schema 28 rejects older Schema 27 reports; regenerate baselines with the v0.5.0 CLI.
