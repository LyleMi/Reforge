# Upgrading from 0.1 to 0.2

Reforge 0.2 rejects 0.1 reports, legacy configs, and schema 26 artifacts (preventing converted outputs from claiming unobserved coverage). Install v0.2.0 and regenerate configs/baselines:

```sh
curl -fsSL https://raw.githubusercontent.com/LyleMi/Reforge/v0.2.0/scripts/install.sh | sh -s -- --version v0.2.0
# Windows: & ([scriptblock]::Create((irm https://raw.githubusercontent.com/LyleMi/Reforge/v0.2.0/scripts/install.ps1))) -Version v0.2.0
```

## Breaking changes

- **CLI:** replaced `scan` / `reforge-scan` / `reforge-flow` with `reforge analyze` (`--analysis codebase` default, `--analysis dataflow`, or both); removed `--profile`, `--pack`, and Dataflow `mode`.
- **Config (`version = 2`):** regenerate via `reforge init`; `analysis.lenses` → `analysis.enabled`, `catalog` → `rules` (full IDs in `enable`/`disable`/`enforce`), `structure` → `codebase`, Dataflow `sink-symbols` → single-language `[[dataflow.policies]]` with exact `path` + `symbol` sinks.
- **Reports (schema 27):** regenerate older baselines (`ri7-*`/`re7-*` IDs, typed subjects, `content_fingerprint`, required `provenance`, per-Issue baseline states).
- **Rust API:** construct via `Issue::new(IssueInput { .. })` and `Report::new(ReportInput { .. })` with required `provenance`.
- **Workflow & Unity:** restart artifact v5 runs on v6 (`Scanned` → `Imported`, unified `notes`, schema 27 verification); Unity runs separately via `reforge-unity` (`reforge.unity`).
