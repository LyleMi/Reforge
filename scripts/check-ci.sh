#!/usr/bin/env sh
set -eu

repo_root=$(CDPATH= cd "$(dirname "$0")/.." && pwd -P)
cd "$repo_root"

echo "==> Rust formatting"
cargo fmt --all -- --check

echo "==> Rust lint"
cargo clippy --locked --workspace --all-targets -- -D warnings

echo "==> Rust tests"
cargo test --locked --workspace --all-targets

echo "==> Rust workspace build"
cargo build --locked --workspace

echo "==> Installer distribution"
sh scripts/test-install-agent-workflow.sh
sh scripts/test-install.sh

echo "==> GitHub Action"
bash scripts/test-github-action.sh

echo "==> Release analyzer and full-rule self audit"
cargo build --locked --release -p reforge-cli
scripts/check-self-audit.sh target/release/reforge target/self-audit

echo "==> Package contents"
cargo package --locked --allow-dirty -p reforge-schema
cargo package --locked --allow-dirty --no-verify -p reforge-output
cargo package --locked --allow-dirty --no-verify -p reforge-engine
cargo package --locked --allow-dirty --no-verify -p reforge-cli
cargo package --locked --allow-dirty --list -p reforge-engine > target/reforge-engine-package-files.txt
cargo package --locked --allow-dirty --list -p reforge-cli > target/reforge-cli-package-files.txt
grep -Fx build.rs target/reforge-engine-package-files.txt
grep -Fx src/main.rs target/reforge-cli-package-files.txt

echo "Local CI gate passed."
