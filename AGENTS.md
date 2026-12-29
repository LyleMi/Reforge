# Repository Guidelines

## Workspace Layout

Rust 2024 workspace (4 core members, MSRV 1.88) for Codebase agent code-quality guardrails:
- `tools/reforge`: `reforge-cli` (`check`, `analyze`, `rules`, `init`, `config`, `hook`, `summary`).
- `crates/reforge-engine`: canonical workspace index (`index.rs`), execution planning, detectors, evidence aggregation, report projection.
- `crates/reforge-schema` / `crates/reforge-output`: schema 28 report model (`Report`, `RuleMaturity`, `SuppressionSummary` with `unused_config_suppressions`) and renderers (`human`, `json`, `sarif`).

## Commands

- `cargo fmt --all -- --check` / `cargo clippy --locked --workspace --all-targets -- -D warnings`
- `cargo test --locked --workspace --all-targets`
- `cargo run --locked -p reforge-cli -- check . --staged`
- `cargo run --locked -p reforge-cli -- analyze . --analysis codebase --reproducible`

## Conventions & Verification

- Idiomatic `cargo fmt` Rust; preserve `cli`/`index`/`scan`/`detectors`/`lang`/`model`/`evidence_analysis`/`output` boundaries (enforced by `[architecture]` layers in `reforge.toml`). Reserve `scan` for source collection, `Codebase` for the public analysis, `DetectedEvidence` for detector output, and `Issue`/`Evidence` for report types. Use `snake_case` functions/tests, `PascalCase` types, and `--kebab-case` CLI flags.
- Colocate unit tests by behavior (`parses_output_format`, `catches_deleted_test_file`) covering isolation, exclusions, thresholds, ordering, coverage, anti-gaming guards, and report fields. After code changes, run the workspace suite plus reproducible Codebase self-analysis; verify determinism, coverage receipts, gates, and zero stale suppressions, and disclose partial coverage, `unknown` baseline states, and suppressions.
- Commits: imperative lowercase Conventional Commits (`feat(codebase): ...`, `fix(report): ...`) without trailing period, scoped to one change. PRs list user-visible impact, validation commands, linked issues, and sample report diffs when formatting changes.
- Never commit generated outputs or build artifacts. Preserve default exclusions (`target`, `node_modules`, `dist`, `build`) unless explicitly changing generated-file scanning.
