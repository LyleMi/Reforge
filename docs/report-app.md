# HTML report

The offline React UI renders schema 28 reports (`reforge analyze . --output html --output-file reforge-report.html`) directly in any browser with zero network calls or external assets, packaged as an isolated IIFE bundle that never pollutes `window` globals.

<figure class="docs-preview-figure">
  <img src="assets/report-preview.png" alt="Reforge HTML Evidence Workbench">
</figure>

## Interactive workbench

- **Filter & search:** combine analysis, kind (`policy` / `advisory`), maturity (`stable` / `preview`), baseline state, and free-text search (press `/` to focus search, `Esc` to clear, or click **Filter rule** on any evidence card). Typing intermediate search queries preserves your selected Issue and `#issue=<id>` hash cleanly.
- **Evidence & measurements:** inspect locations, direction-aware value-vs-threshold measurements (for both maximum-bound and inclusive minimum-bound metrics), and ordered Dataflow witnesses; click any location pill, rule ID, or technical ID to copy it.
- **Deep links & locale:** selecting an Issue updates `#issue=<id>` for shareable links; switch between `EN` and `中文` (persisted via `?lang=en|zh-CN` and local storage).
- **Coverage & suppressions:** the top banner links straight to the **Coverage** panel, showing per-language capability receipts, active rules, disabled rules, explicit limitations, `suppression.by_rule`, and stale `unused_config_suppressions`.

## Local development & embedded assets

```sh
cd web/report-app
npm ci && npm run typecheck && npm test && npm run build && npm run test:e2e
```

`npm run build` emits directly to `crates/reforge-output/assets/report-app.{js,css}` (embedded into `reforge-output` for offline HTML rendering). Commit `web/report-app` changes together with regenerated `crates/reforge-output/assets/report-app.{js,css}`.
