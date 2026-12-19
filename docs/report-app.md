# HTML report

The offline React UI renders schema 27 reports (Issues, Evidence, measurements, typed Dataflow witnesses, per-analysis coverage, suppressions, optional baseline comparison) without raw metrics, Flow IR, or arbitrary JSON extensions.

```sh
cd web/report-app
npm ci && npm test && npm run test:e2e && npm run build
```

Commit `web/report-app` changes together with regenerated `assets/report-app.{js,css}` and synchronized `crates/reforge-output/assets/report-app.{js,css}` (embedded into `reforge-output` for offline HTML rendering).
