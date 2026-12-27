# Repository Guidelines

## Workspace Layout

Rust 2024 workspace (8 members) for Codebase and Dataflow refactoring analysis:
- `tools/reforge`: `reforge-cli` (`analyze`, `rules`, `init`, `config`, `comments`, `check`, `map`).
- `crates/reforge-engine`: workspace indexing, execution planning, detectors, evidence aggregation, report projection.
- `crates/reforge-schema` / `crates/reforge-output`: schema 27 report model and renderers.
- `crates/reforge-unity-engine` & `tools/reforge-unity` (experimental Unity analyzer), `tools/reforge-workflow` (optional report consumer), and `tools/reforge-calibrate` (offline corpus calibration): outside the core analyzer model.
- `web/report-app`: React UI; committed generated assets live directly at `crates/reforge-output/assets/report-app.{js,css}` and are embedded in `reforge-output`.

## Commands

- `cargo fmt` / `cargo clippy --workspace --all-targets --all-features -- -D warnings` / `cargo test --workspace --all-targets --all-features`
- `cargo run -p reforge-cli -- analyze . --analysis codebase --reproducible`
- `cargo run -p reforge-cli -- analyze . --analysis dataflow --output json --reproducible`
- `cargo run -p reforge-cli -- analyze . --analysis codebase --analysis dataflow --reproducible`

## Conventions & Verification

- Idiomatic `cargo fmt` Rust; preserve `cli`/`scan`/`detectors`/`lang`/`model`/`evidence_analysis`/`output` boundaries. Reserve `scan` for source collection, `Codebase`/`Dataflow` for public analyses, `DetectedEvidence` for detector output, and `Issue`/`Evidence` for report types. Use `snake_case` functions/tests, `PascalCase` types, and `--kebab-case` CLI flags.
- Colocate unit tests by behavior (`parses_output_format`, `groups_similar_functions`) covering isolation, exclusions, thresholds, ordering, witnesses, coverage, and report fields. After code changes, run the workspace suite plus Codebase, Dataflow, and combined reproducible self-analysis; verify determinism, coverage receipts, and gates, and disclose Dataflow partial coverage, `unknown` baseline states, and suppressions.
- Commits: imperative lowercase Conventional Commits (`feat(codebase): ...`, `fix(report): ...`) without trailing period, scoped to one change. PRs list user-visible impact, validation commands, linked issues, and sample report diffs when formatting changes.
- Never commit generated outputs or build artifacts except `crates/reforge-output/assets/report-app.{js,css}`. Preserve default exclusions (`target`, `node_modules`, `dist`, `build`) unless explicitly changing generated-file scanning.
