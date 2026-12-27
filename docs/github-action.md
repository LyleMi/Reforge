# GitHub Action

Use `LyleMi/Reforge@v0.4.0` to run Reforge in GitHub Actions on Linux (`x86_64`), macOS (`x86_64`, `arm64`), and Windows (`x86_64`) runners.

The action supports two modes:

- **`check` (default):** diff-scoped structural review (`reforge check`) plus anti-gaming guards (`config_tampering`, `test_weakening`, `coverage_regression`).
- **`analyze`:** full workspace Codebase and/or Dataflow analysis (`reforge analyze`) with JSON, SARIF 2.1.0, standalone HTML reports, baselines, and explicit acceptance gates.

## Quick start: pull request check

Run diff-scoped checks and anti-gaming guards on every pull request. Pass `fetch-depth: 0` to `actions/checkout` so the action can compute `<base_sha>...HEAD` automatically (on shallow clones it warns and falls back gracefully to staged/working-tree scope).

```yaml
name: Reforge PR check

on:
  pull_request:

permissions:
  contents: read

jobs:
  reforge-check:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0

      - name: Run Reforge diff check
        uses: LyleMi/Reforge@v0.4.0
```

To allow a reviewed weakening change to `reforge.toml` (such as a new suppression or raised threshold), set `allow-config-changes: 'true'`. To report findings in the step summary without blocking merge while rolling out, set `advisory: 'true'`.

## Full analysis with SARIF and GitHub Code Scanning

Run full workspace analysis, generate SARIF 2.1.0 output, and upload results to GitHub Code Scanning.

```yaml
name: Reforge Code Scanning

on:
  push:
    branches: [main]
  pull_request:

permissions:
  contents: read
  security-events: write

jobs:
  reforge-sarif:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Analyze repository
        id: reforge
        uses: LyleMi/Reforge@v0.4.0
        with:
          mode: analyze
          analysis: both
          sarif-file: target/reforge.sarif
          json-file: target/reforge.json

      - name: Upload SARIF to GitHub Code Scanning
        if: always() && steps.reforge.outputs.sarif-file != ''
        uses: github/codeql-action/upload-sarif@v3
        with:
          sarif_file: ${{ steps.reforge.outputs.sarif-file }}
```

## Standalone HTML report artifact

Generate a self-contained interactive HTML report and attach it as a workflow artifact.

```yaml
name: Reforge HTML report

on:
  workflow_dispatch:
  pull_request:

permissions:
  contents: read

jobs:
  reforge-html:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Generate HTML report
        id: reforge
        uses: LyleMi/Reforge@v0.4.0
        with:
          mode: analyze
          analysis: codebase
          html-file: target/reforge-report.html

      - name: Upload HTML report
        if: always() && steps.reforge.outputs.html-file != ''
        uses: actions/upload-artifact@v4
        with:
          name: reforge-report
          path: ${{ steps.reforge.outputs.html-file }}
          retention-days: 14
```

## Baseline and acceptance gating

Fail CI only on `new`, `updated`, or `unknown` policy Issues (plus any explicitly selected `--gate-rule` acceptance rules) relative to a checked-in schema 27 baseline. Store baselines outside the scanned tree or exclude them via `reforge.toml`.

```yaml
name: Reforge baseline gate

on:
  pull_request:

permissions:
  contents: read

jobs:
  reforge-gate:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Run baseline gate
        id: reforge
        uses: LyleMi/Reforge@v0.4.0
        with:
          mode: analyze
          config: reforge.toml
          baseline: .ci/reforge-baseline.json
          gate: new
          gate-rules: |
            reforge.codebase.redefined_name
            reforge.codebase.dependency_cycle
          sarif-file: target/reforge.sarif
          html-file: target/reforge.html
```

- `gate: new` requires `baseline` and fails closed on `new`, `updated`, or `unknown` policy Issues as well as coverage regressions on selected `gate-rules`.
- `gate: all` fails on every current policy Issue and every current finding for selected `gate-rules`.
- Setting `advisory: 'true'` keeps the step green on finding or gate failures while preserving the raw CLI status in `outputs.exit-code` and writing JSON, SARIF, HTML, and the step summary. Operational errors (invalid configuration, missing binary, invalid flags) still fail the step.

## Step summary and coverage receipts

When `step-summary` is `'true'` (default), the action appends a concise Markdown summary to `$GITHUB_STEP_SUMMARY` containing:

- Execution mode, status (`PASS`, `FAIL`, or `FAIL (advisory)`), and raw exit code.
- Findings count (split by `advisory` vs `policy` in `analyze` mode, plus `skipped_preexisting` and any fail-closed `unknown_baseline` states in `check` mode).
- Suppressions count and baseline comparison counts when applicable.
- Coverage receipts per analysis (`observed`, `partial`, `unsupported`, `not_applicable`), per-language file counts, and explicit limitation codes (such as Dataflow partial coverage or `unresolved_*` counts).
- Top findings table with rule ID, location, and message.

## Inputs

| Input | Default | Description |
| --- | --- | --- |
| `mode` | `'check'` | Execution mode: `'check'` (diff-scoped structural review + anti-gaming guards) or `'analyze'` (full workspace scan). |
| `version` | `'v0.4.0'` | Release tag to download (for example `'v0.4.0'` or `'latest'`). Ignored when `binary-path` is set. |
| `path` | `'.'` | Target directory or file to scan. |
| `config` | `''` | Optional path to a `reforge.toml` configuration file. |
| `diff` | `''` | Optional git ref or range for `check` mode (for example `'origin/main...HEAD'`). When empty on `pull_request` events, auto-computes `<base_sha>...HEAD` if git history allows, else falls back gracefully to staged/working-tree scope. |
| `analysis` | `'codebase'` | Analysis selection: `'codebase'`, `'dataflow'`, or `'both'`. |
| `baseline` | `''` | Optional baseline schema 27 JSON report path. |
| `gate` | `''` | Optional CI gate mode for `analyze` mode: `'new'` (requires `baseline`) or `'all'`. |
| `gate-rules` | `''` | Optional whitespace-, comma-, or newline-separated list of `--gate-rule` IDs for `analyze` mode (requires `gate`). |
| `advisory` | `'false'` | When `'true'`, report findings and write outputs without failing the step on check or gate failures. |
| `allow-config-changes` | `'false'` | When `'true'`, pass `--allow-config-changes` in `check` mode to permit reviewed weakening edits to `reforge.toml`. |
| `sarif-file` | `''` | Optional file path to write a SARIF 2.1.0 report (`analyze` mode only). |
| `html-file` | `''` | Optional file path to write a standalone HTML report (`analyze` mode only). |
| `json-file` | `''` | Optional file path to write the JSON report (defaults to a runner temp path when omitted). |
| `extra-args` | `''` | Optional extra CLI arguments passed to `reforge` (quote-aware whitespace splitting; never evaluated by a shell). |
| `binary-path` | `''` | Optional path to an already-built `reforge` binary (skips release download and checksum verification). |
| `repository` | `'LyleMi/Reforge'` | GitHub repository (`owner/repo`) hosting Reforge release archives. |
| `release-base-url` | `''` | Optional base URL override for release downloads (for mirrors or offline testing). |
| `step-summary` | `'true'` | When `'true'`, append a concise Markdown summary to `$GITHUB_STEP_SUMMARY`. |

## Outputs

| Output | Description |
| --- | --- |
| `exit-code` | Exit code returned by `reforge` before `advisory` handling (`'0'` on pass/clean, non-zero on findings or gate failure). |
| `findings-count` | Number of findings (`check` mode) or Issues (`analyze` mode) parsed from the JSON report. |
| `json-file` | Path to the generated JSON report. |
| `sarif-file` | Path to the generated SARIF report (empty if not requested). |
| `html-file` | Path to the generated standalone HTML report (empty if not requested). |
| `binary-path` | Resolved path to the `reforge` binary used for execution. |

## Verification and security

- **Verified release downloads:** When `binary-path` is not provided, the action downloads the platform archive (`reforge-linux-x86_64.tar.gz`, `reforge-macos-x86_64.tar.gz`, `reforge-macos-aarch64.tar.gz`, or `reforge-windows-x86_64.zip`) alongside `SHA256SUMS`, verifies the SHA-256 digest before extracting, and validates `reforge --version` against the requested release tag.
- **Injection-safe input handling:** `action.yml` passes every input strictly through environment variables (`INPUT_*`) rather than interpolating `${{ inputs.* }}` into shell scripts. `extra-args` is tokenized directly into argument arrays without `eval` or `Invoke-Expression`.
- **Self-hosted and offline environments:** Pass `binary-path` to use a pre-installed `reforge` binary, or `release-base-url` to pull verified release archives and `SHA256SUMS` from an internal mirror.
