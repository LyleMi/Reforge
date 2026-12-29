# Contributing

Follow `AGENTS.md`. Keep changes scoped, behavior-focused, and covered by targeted tests.

## Architecture & rule contracts

- Core CLI belongs in `tools/reforge` backed by typed `Config` — do not add peer analyzer binaries.
- Every `RuleSpec` declares `Codebase` ownership, explicit maturity (`RuleMaturity::Stable` or `RuleMaturity::Preview`), namespaced family, description, accurately implemented languages, default state, measurements, and positive/negative tests.

## Build, test & CI gate (Rust 1.88+)

```sh
scripts/check-ci.sh             # full gate: fmt, clippy, workspace tests, installers, Action, self-audit, packaging
scripts/install-git-hooks.sh    # optional pre-push hook
```

Self-audit (`scripts/check-self-audit.sh`) enforces zero Codebase issues, zero `unused_config_suppressions`, and byte-identical repeated Schema 28 reports.

## Docs site

- **Docs site** (`mdbook` 0.5.x; CI pins v0.5.4): build to `target/docs-site` via `scripts/build-docs.sh` or serve locally via `scripts/serve-docs.sh` (both run `mdbook` directly).

## Compatibility & PR rules

- **Schema changes** (JSON/SARIF are external contracts): bump `reforge_schema::REPORT_SCHEMA_VERSION`, update `docs/report-schema.md` and output tests, and state compatibility impact. Never add priority, confidence, severity, or hotspot ranking fields.
- **Commits & PRs:** lowercase Conventional Commits without trailing period (`feat(codebase): ...`, `fix(report): ...`). PRs note user-visible impact, validation commands, linked issues, and sample report diffs when formatting changes.
