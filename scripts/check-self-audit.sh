#!/usr/bin/env sh
set -eu

repo_root=$(CDPATH= cd "$(dirname "$0")/.." && pwd -P)
analyzer=${1:-"$repo_root/target/release/reforge"}
audit_dir=${2:-"$repo_root/target/self-audit"}

if ! command -v jq >/dev/null 2>&1; then
    echo "error: jq is required for the self-audit gate" >&2
    exit 1
fi

if [ ! -x "$analyzer" ]; then
    echo "error: analyzer is not executable: $analyzer" >&2
    echo "build it with: cargo build --locked --release -p reforge-cli" >&2
    exit 1
fi

mkdir -p "$audit_dir"

run_analysis() {
    "$analyzer" analyze "$repo_root" "$@" --reproducible
}

run_analysis --analysis codebase --output json --output-file "$audit_dir/codebase.json" --metrics-output "$audit_dir/metrics.json"
run_analysis --analysis codebase --output json --output-file "$audit_dir/codebase-repeat.json" --metrics-output "$audit_dir/metrics-repeat.json"

cmp "$audit_dir/codebase.json" "$audit_dir/codebase-repeat.json"
cmp "$audit_dir/metrics.json" "$audit_dir/metrics-repeat.json"

test "$(jq '.schema_version' "$audit_dir/codebase.json")" = "28"

jq -e '(.suppression.unused_config_suppressions // []) | length == 0' "$audit_dir/codebase.json" >/dev/null

codebase_issue_count=$(jq '.summary.issue_count' "$audit_dir/codebase.json")
if [ "$codebase_issue_count" != "0" ]; then
    echo "error: Codebase self-audit reported $codebase_issue_count issue(s):" >&2
    jq -r '.issues[] | "  - [\(.evidence[0].rule)] \(.title)"' "$audit_dir/codebase.json" >&2
    exit 1
fi

jq -e '(.coverage.codebase.scanned_files // 0) > 0' "$audit_dir/codebase.json" >/dev/null

echo "Self-audit gate passed: deterministic schema 28 report, zero Codebase issues, zero stale suppressions."
