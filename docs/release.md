# Release

Release archives ship only the `reforge` binary, `README`, `LICENSE`, and `reforge-analyze` skill (`reforge-{linux-x86_64,macos-x86_64,macos-aarch64}.tar.gz`, `reforge-windows-x86_64.zip`, plus `SHA256SUMS` verified before atomic install + `--version` check). Keep `workspace.package.version` synced across distributed skills, `skills/SKILL.template.md`, `reforge-investigator.toml`, `.codex-plugin/*.json`, `.claude-plugin/plugin.json`, `.claude-plugin/marketplace.json`, `.antigravity-plugin/plugin.json`, and the default `version` input in `action.yml` (enforced by tests and release smoke checks).

## Pre-release validation

```sh
scripts/check-ci.sh
cargo run --locked -p reforge-calibrate -- corpus validate --manifest calibration/corpus.toml
cargo run --locked -p reforge-calibrate -- verify-promotion --corpus calibration/corpus.toml
```

Smoke-test all output formats (`human|html|json|yaml|sarif`) and debug sidecars (`--metrics-output`, `--flow-ir-output`).

## Calibration gate & crates.io publish

`calibration.yml` runs the release binary twice per analysis mode (Codebase, Dataflow, combined) across all 15 frozen corpus commits, verifies determinism/isolation/coverage/sidecars, and uploads SHA-256 audit manifests (no LLM calls). Release CI runs `verify-promotion` over those manifests; any stable/default rule lacking digest-bound review evidence fails closed (preview-only registries report `0` candidates and pass).

Publish core crates in dependency order (Unity, workflow, and calibration crates stay unpublished; `reforge-cli` installs `reforge`), checking `cargo package --list` and verifying each dependent crate once its upstream lands:

```sh
cargo publish -p reforge-schema
cargo publish -p reforge-output
cargo publish -p reforge-engine
cargo publish -p reforge-cli
```
