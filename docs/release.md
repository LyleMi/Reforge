# Release

Release archives ship only the lean `reforge` binary, `README.md`, `LICENSE`, and `reforge-analyze` skill across 5 targets (`reforge-{linux-x86_64,linux-aarch64,macos-x86_64,macos-aarch64}.tar.gz`, `reforge-windows-x86_64.zip`, plus `SHA256SUMS` verified before atomic install + `--version` check). Keep `workspace.package.version` synced across:

- `.codex-plugin/plugin.json`, `.codex-plugin/bundle.json` (`report_schema = 28`)
- `.claude-plugin/plugin.json`, `.claude-plugin/marketplace.json`
- `.antigravity-plugin/plugin.json`
- `web/report-app/package.json`
- `skills/SKILL.template.md`, `skills/reforge-analyze/SKILL.md`
- `action.yml`, `scripts/action-run.sh`, `scripts/action-run.ps1`

All version alignments and native hook manifests (`hooks.json`, `hooks/hooks.json`, `hooks/dsh-hooks.json`) are enforced automatically by `release.yml` preflight and installer tests.

## Pre-release validation

```sh
scripts/check-ci.sh
```

`release.yml` gates every release build on `preflight`, `lint` (`cargo fmt`, `cargo clippy`, `--no-default-features` tests), `msrv` (Rust 1.88), and `self-audit` (`scripts/check-self-audit.sh` verifying deterministic Schema 28 reports and zero stale suppressions). Smoke-test all output formats (`human|html|json|sarif`), `reforge hook stop --help`, `reforge summary --help`, and debug sidecars (`--metrics-output`, `--diagnostics-output`).

## crates.io publish

Publish the 4 core crates in dependency order (`reforge-cli` installs `reforge`), checking `cargo package --list` and verifying each dependent crate once its upstream lands:

```sh
cargo publish -p reforge-schema
cargo publish -p reforge-output
cargo publish -p reforge-engine
cargo publish -p reforge-cli
```
