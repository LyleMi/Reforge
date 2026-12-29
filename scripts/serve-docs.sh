#!/usr/bin/env sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
destination=${1:-target/docs-site}

cd "$repo_root"
exec mdbook serve -d "$destination"
