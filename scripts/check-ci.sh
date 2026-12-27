#!/usr/bin/env sh
set -eu

repo_root=$(CDPATH= cd "$(dirname "$0")/.." && pwd -P)
cd "$repo_root"

echo "==> Rust formatting"
cargo fmt --all -- --check

echo "==> Rust lint"
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings

echo "==> Rust tests (all features)"
cargo test --locked --workspace --all-targets --all-features

echo "==> Rust tests (lean default without extended-comments)"
cargo test --locked --workspace --no-default-features

echo "==> Rust workspace build"
cargo build --locked --workspace

echo "==> Installer distribution"
sh scripts/test-install-agent-workflow.sh
sh scripts/test-install.sh

echo "==> GitHub Action"
bash scripts/test-github-action.sh

echo "==> Report app"
(
    cd web/report-app
    npm ci
    npm run typecheck
    npm test
    npm run build
    npm run test:e2e
)
git diff --exit-code -- crates/reforge-output/assets/report-app.js crates/reforge-output/assets/report-app.css

echo "==> Release analyzer and full-rule self audit"
cargo build --locked --release -p reforge-cli
scripts/check-self-audit.sh target/release/reforge target/self-audit

echo "==> Package contents"
cargo package --locked --allow-dirty -p reforge-schema
cargo package --locked --allow-dirty --no-verify -p reforge-output
cargo package --locked --allow-dirty --no-verify -p reforge-engine
cargo package --locked --allow-dirty --no-verify -p reforge-cli
cargo package --locked --allow-dirty --list -p reforge-output > target/reforge-output-package-files.txt
cargo package --locked --allow-dirty --list -p reforge-engine > target/reforge-engine-package-files.txt
cargo package --locked --allow-dirty --list -p reforge-cli > target/reforge-cli-package-files.txt
grep -Fx assets/report-app.css target/reforge-output-package-files.txt
grep -Fx assets/report-app.js target/reforge-output-package-files.txt
grep -Fx build.rs target/reforge-engine-package-files.txt
grep -Fx src/main.rs target/reforge-cli-package-files.txt

echo "==> Documentation, sample, and Playground"
if ! command -v mdbook >/dev/null 2>&1; then
    echo "error: mdbook 0.5.x (>= 0.5.4) is required; install it with: cargo install mdbook --version 0.5.4 --locked" >&2
    exit 1
fi
mdbook_version=$(mdbook --version)
case "$mdbook_version" in
    "mdbook v0.5."*)
        mdbook_patch=${mdbook_version#"mdbook v0.5."}
        mdbook_patch=${mdbook_patch%%[!0-9]*}
        if [ -z "$mdbook_patch" ] || [ "$mdbook_patch" -lt 4 ]; then
            echo "error: mdbook >= 0.5.4 (0.5.x) is required, found: $mdbook_version" >&2
            exit 1
        fi
        if [ "$mdbook_version" != "mdbook v0.5.4" ]; then
            echo "warning: CI pins mdbook v0.5.4; continuing with $mdbook_version" >&2
        fi
        ;;
    *)
        echo "error: mdbook 0.5.x (>= 0.5.4) is required, found: $mdbook_version" >&2
        exit 1
        ;;
esac
REFORGE_BIN="$repo_root/target/release/reforge" node scripts/build-pages.mjs target/docs-site

echo "Local CI gate passed."
