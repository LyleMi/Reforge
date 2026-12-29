# Repository Guidelines

## Workspace Layout

Rust 2024 workspace (4 core members, MSRV 1.88) for Codebase agent code-quality guardrails:
- `tools/reforge`: `reforge-cli` (`analyze`, `rules`, `init`, `config`, `comments`, `check`, `map`, `hook`, `summary`). Optional `extended-comments` Cargo feature (default OFF) enables 13 extra comment-cleanup-only Tree-sitter grammars.
- `crates/reforge-engine`: canonical workspace index (`index.rs`), execution planning, detectors, evidence aggregation, report projection.
- `crates/reforge-schema` / `crates/reforge-output`: schema 28 report model (`Report`, `RuleMaturity`, `SuppressionSummary` with `unused_config_suppressions`) and renderers (`human`, `html`, `json`, `sarif`).
- `web/report-app`: offline React UI (IIFE bundle); committed generated assets live directly at `crates/reforge-output/assets/report-app.{js,css}` and are embedded in `reforge-output`.

## Commands

- `cargo fmt --all -- --check` / `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `cargo test --workspace --all-targets --all-features` and `cargo test --workspace --no-default-features`
- `cargo run -p reforge-cli -- check . --staged`
- `cargo run -p reforge-cli -- analyze . --analysis codebase --reproducible`

## Conventions & Verification

- Idiomatic `cargo fmt` Rust; preserve `cli`/`index`/`scan`/`detectors`/`lang`/`model`/`evidence_analysis`/`output` boundaries (enforced by `[architecture]` layers in `reforge.toml`). Reserve `scan` for source collection, `Codebase` for the public analysis, `DetectedEvidence` for detector output, and `Issue`/`Evidence` for report types. Use `snake_case` functions/tests, `PascalCase` types, and `--kebab-case` CLI flags.
- Colocate unit tests by behavior (`parses_output_format`, `groups_similar_functions`) covering isolation, exclusions, thresholds, ordering, coverage, anti-gaming guards, and report fields. After code changes, run the workspace suite (both `--all-features` and `--no-default-features`) plus reproducible Codebase self-analysis; verify determinism, coverage receipts, gates, and zero stale suppressions, and disclose partial coverage, `unknown` baseline states, and suppressions.
- Commits: imperative lowercase Conventional Commits (`feat(codebase): ...`, `fix(report): ...`) without trailing period, scoped to one change. PRs list user-visible impact, validation commands, linked issues, and sample report diffs when formatting changes.
- Never commit generated outputs or build artifacts except `crates/reforge-output/assets/report-app.{js,css}`. Preserve default exclusions (`target`, `node_modules`, `dist`, `build`) unless explicitly changing generated-file scanning.
