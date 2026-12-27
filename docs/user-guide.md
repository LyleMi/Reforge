# User guide

## Install

Release installers fetch the platform archive (Linux x86_64, macOS x86_64/aarch64, Windows x86_64), verify `SHA256SUMS`, validate `reforge --version`, atomically replace the binary, and install the `reforge-analyze` skill (`--agent` / `-Agent`: `codex` default, `claude`, `agy`, `dsh`, or `all`; `--skip-skill` / `-SkipSkill` to omit) without mutating `PATH`:

```sh
# Linux / macOS (default: ${REFORGE_INSTALL_DIR:-$HOME/.local/bin})
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/main/scripts/install.sh | sh
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/v0.4.0/scripts/install.sh | sh -s -- --version v0.4.0 --bin-dir "$HOME/.local/bin" --agent codex
```

```powershell
# Windows x86_64 (default: %LOCALAPPDATA%\Reforge\bin)
$installer = Join-Path $env:TEMP "install-reforge.ps1"
irm https://raw.githubusercontent.com/LyleMi/Reforge/v0.4.0/scripts/install.ps1 -OutFile $installer
& $installer  # optional: -Version v0.4.0 -BinDir C:\Tools\Reforge -Agent codex
```

From a source checkout, run `scripts/install-reforge.{sh,ps1,bat}` (`cargo install --path`). For full coding-agent plugins, Stop hooks, and CI workflows, see [Agent & CI Integrations](integrations.md) and [GitHub Action](github-action.md).

## Analyze & output

```sh
reforge analyze . --reproducible                                         # Codebase (default 4 preview rules)
reforge analyze . --analysis dataflow --output json --reproducible       # Dataflow only
reforge analyze . --analysis codebase --analysis dataflow --reproducible # Combined (shared index)
```

- **Formats:** `--output human|html|json|yaml|sarif`, `--output-file PATH`, plus optional single-scan multi-format sidecars (`--json-output PATH`, `--sarif-output PATH`, `--html-output PATH`) to emit multiple formats from one workspace scan.
- **Debug sidecars (opt-in):** `--metrics-output metrics.json`, `--flow-ir-output flow-ir.json`, `--diagnostics-output diagnostics.json`.
- **Inspect & override:** `reforge init`, `reforge config {validate,show}`, `reforge rules --output json`, `--set key=value`.
- **Comments:** `reforge comments pick . --candidates` and `reforge comments clean . --text '...' [--apply | --all --apply]` ([comments.md](comments.md)).

## Diff checks & architecture maps

```sh
# Diff-scoped structural review & anti-gaming guards (working tree, staged, ref range, or explicit files)
reforge check . --staged
reforge check . --diff main...HEAD --baseline reforge-baseline.json
reforge check . --files src/auth.ts --output json

# Deterministic repository truth tables (resources, routes, vocabularies, topology)
reforge map .                                 # Markdown summary
reforge map . --output json --output-file map.json
```

- `reforge check` evaluates changed files against repository-level rules and fails closed on config tampering (`--allow-config-changes` to opt out after review), test weakening, or coverage regressions; pass `--advisory` to report without exiting non-zero ([agent-workflows.md](agent-workflows.md), [integrations.md](integrations.md), [github-action.md](github-action.md)).
- `reforge map` exports a deterministic snapshot of observed workspace facts for human review or agent context.

## Reading reports

- `issues` is the sole decision unit: each `Issue` pairs a typed `subject` with `evidence` (rule ID, measurements, locations, optional ordered Dataflow witness). Reforge emits no health score, severity, priority, or defect probability.
- Inspect `coverage` (analysis status, per-language receipts, limitations, rule executions, suppression counts) before interpreting zero Issues; Dataflow never renders partial/unresolved paths as exact.

## Baselines and CI gates

Baselines require a compatible schema with matching producer name, identity scheme, and workspace identity (producer version and unrelated analyses may differ). Coverage, scope, config, policy, or rule-semantic shifts mark affected items `unknown` instead of `new`/`absent`.

```sh
reforge analyze . --output json --output-file current.json \
  --baseline reforge-baseline.json --gate new --reproducible
```

- `--gate new`: fails on `new`, `updated`, or `unknown` policy Issues.
- `--gate all`: fails on every current policy Issue.
- Only `stable` rules in `rules.enforce` emit `policy` Issues; preview rules emit `advisory` Issues.

### Explicit repository acceptance rules

Gate selected enabled preview rules via repeatable `--gate-rule <rule-id>` without altering `advisory`/`policy` kinds (reports write before returning gate failure):

```sh
reforge analyze . --output json --output-file current.json \
  --baseline reforge-baseline.json --gate new \
  --gate-rule reforge.codebase.redefined_name --reproducible
```

- `--gate all --gate-rule ...` rejects all current findings for selected rules; `--gate new --gate-rule ...` accepts `unchanged` findings and rejects `new`, `updated`, or `unknown` (including unprovable disappearances).
- Fails closed on missing/disabled selected rules, partial/unsupported rule coverage, empty scans, or unreviewed scope/ignore/suppression/semantic/config changes (normal source file adds/removes preserve scope fingerprints).
- **Starter config:** [`examples/repository-gate/reforge.toml`](https://github.com/LyleMi/Reforge/blob/main/examples/repository-gate/reforge.toml) — run baseline generation with `--config examples/repository-gate/reforge.toml --output json --output-file <outside-tree>/baseline.json --diagnostics-output <outside-tree>/diagnostics.json --reproducible` (store baselines outside scanned trees; run repos sequentially), then gate subsequent runs with `--baseline ... --gate new --gate-rule ...`.

## Troubleshooting

- **Partial coverage:** pass `--diagnostics-output diagnostics.json` (written even on gate failure; store outside scanned trees) for untruncated read/syntax failures and discovered/analyzed counts.
- **Zero Issues:** verify `coverage`, enabled rules, and capability limitations before assuming clean code.
- **Incompatible baseline/report:** regenerate with the current CLI rather than hand-editing legacy JSON.
- **Rejected Dataflow policy:** confirm a single supported language and that each sink `path` + `symbol` resolves to one public declaration.
