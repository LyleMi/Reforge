# Contributing

Follow `AGENTS.md`. Keep changes scoped, behavior-focused, and covered by targeted tests.

## Architecture & rule contracts

- Core CLI belongs in `tools/reforge` backed by typed `Config` — do not add peer analyzer binaries.
- Every `RuleSpec` declares a single owner (`Codebase` or `Dataflow`), explicit maturity (`RuleMaturity::Stable` or `RuleMaturity::Preview`), namespaced family, description, accurately implemented languages, default state, measurements, and positive/negative tests.
- Dataflow frontends emit language-neutral Flow IR: emit exact edges only for proven semantics, record dynamic/unsupported constructs as coverage limitations, and test positive/negative/partial/unsupported cases.

## Build, test & CI gate (Rust 1.88+)

```sh
scripts/check-ci.sh             # full gate: fmt, clippy, --all-features & --no-default-features tests, installers, Action, report-app, self-audit, packaging, mdBook
scripts/install-git-hooks.sh    # optional pre-push hook
```

Self-audit (`scripts/check-self-audit.sh`) enforces zero Codebase and Dataflow issues, zero `unused_config_suppressions`, byte-identical repeated Schema 28 reports, and isolated/combined coverage parity.

## Report app (`web/report-app`) & docs site

- **Report app** (Node `^22.12.0` / `^24.0.0` / `>=26.0.0`, Vite 8): `cd web/report-app && npm ci && npm run typecheck && npm test && npm run build && npm run test:e2e`. `npm run build` emits directly to `crates/reforge-output/assets/report-app.{js,css}` (the sole committed generated assets). Playwright serves fixtures via pure `node:http` (`e2e/serve.mjs`) and writes failure artifacts to `target/playwright`.
- **Docs site** (`mdbook` 0.5.x; CI pins v0.5.4): build to `target/docs-site` or serve locally via `scripts/{build,serve}-docs.{sh,ps1}` (both delegate to `scripts/build-pages.mjs` / `scripts/serve-pages.mjs` and never write into tracked `docs/sample/`). CI and GitHub Pages validate `/sample/` issue bounds, rule variety, non-zero coverage, playground fixtures (both HTML and `report.json`), and exclusion of generated assets.

## Compatibility & PR rules

- **Schema changes** (JSON/SARIF are external contracts): bump `reforge_schema::REPORT_SCHEMA_VERSION`, update `docs/report-schema.md`, `web/report-app`, `playground`, and output tests, and state compatibility impact. Never add priority, confidence, severity, or hotspot ranking fields.
- **Commits & PRs:** lowercase Conventional Commits without trailing period (`feat(codebase): ...`, `fix(report): ...`). PRs note user-visible impact, validation commands, linked issues, and sample report diffs when formatting changes.
