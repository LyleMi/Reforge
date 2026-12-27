#!/usr/bin/env bash
set -euo pipefail

repo_root="$(CDPATH= cd "$(dirname "$0")/.." && pwd -P)"
action_script="${repo_root}/scripts/action-run.sh"
MODE_CHECK="check"
MODE_ANALYZE="analyze"
ANALYSIS_CODEBASE="codebase"
BOOL_TRUE="true"
BOOL_FALSE="false"

find_reforge_binary() {
    if [ -n "${REFORGE_TEST_BINARY:-}" ] && [ -x "$REFORGE_TEST_BINARY" ]; then
        printf '%s' "$REFORGE_TEST_BINARY"
        return 0
    fi
    local candidate
    for candidate in "${repo_root}/target/debug/reforge" "${repo_root}/target/release/reforge"; do
        if [ -x "$candidate" ]; then
            printf '%s' "$candidate"
            return 0
        fi
    done
    printf '%s\n' "error: reforge binary not found. Run 'cargo build -p reforge-cli' first or set REFORGE_TEST_BINARY." >&2
    exit 1
}

reforge_bin="$(find_reforge_binary)"
ver_line="$("$reforge_bin" --version)"
case "$ver_line" in
    reforge\ *) cli_version="${ver_line#reforge }" ;;
    *) printf 'error: unexpected reforge --version output: %s\n' "$ver_line" >&2; exit 1 ;;
esac
release_tag="v${cli_version}"

test_root="$(mktemp -d "${TMPDIR:-/tmp}/reforge-action-test.XXXXXX")"
trap 'rm -rf "$test_root"' EXIT HUP INT TERM

fail_assert() {
    printf 'Assertion failed: %s\n' "$*" >&2
    exit 1
}

read_output_key() {
    local file="$1"
    local key="$2"
    [ -f "$file" ] || return 0
    awk -F= -v k="$key" '$1 == k { sub(/^[^=]*=/, ""); print; exit }' "$file"
}

LAST_EXIT_CODE=0
LAST_OUTPUT_FILE=""
LAST_SUMMARY_FILE=""
LAST_LOG_FILE=""

run_action_case() {
    local case_name="$1"
    shift
    local case_dir="${test_root}/${case_name}"
    mkdir -p "${case_dir}/runner-temp"
    LAST_OUTPUT_FILE="${case_dir}/github-output.txt"
    LAST_SUMMARY_FILE="${case_dir}/github-summary.md"
    LAST_LOG_FILE="${case_dir}/action.log"
    : > "$LAST_OUTPUT_FILE"
    : > "$LAST_SUMMARY_FILE"

    set +e
    (
        unset INPUT_MODE INPUT_VERSION INPUT_PATH INPUT_CONFIG INPUT_DIFF
        unset INPUT_ANALYSIS INPUT_BASELINE INPUT_GATE INPUT_GATE_RULES
        unset INPUT_ADVISORY INPUT_ALLOW_CONFIG_CHANGES INPUT_SARIF_FILE
        unset INPUT_HTML_FILE INPUT_JSON_FILE INPUT_EXTRA_ARGS INPUT_BINARY_PATH
        unset INPUT_REPOSITORY INPUT_RELEASE_BASE_URL INPUT_STEP_SUMMARY
        unset REFORGE_PR_BASE_SHA REFORGE_LATEST_VERSION GITHUB_EVENT_NAME GITHUB_EVENT_PATH
        export RUNNER_TEMP="${case_dir}/runner-temp"
        export GITHUB_OUTPUT="$LAST_OUTPUT_FILE"
        export GITHUB_STEP_SUMMARY="$LAST_SUMMARY_FILE"
        for kv in "$@"; do export "$kv"; done
        "${BASH:-bash}" "$action_script"
    ) >"$LAST_LOG_FILE" 2>&1
    LAST_EXIT_CODE=$?
    set -e
}

run_local_case() {
    local case_name="$1"
    shift
    run_action_case "$case_name" INPUT_BINARY_PATH="$reforge_bin" INPUT_STEP_SUMMARY="true" "$@"
}

run_check_case() {
    local case_name="$1"
    shift
    run_local_case "$case_name" INPUT_MODE="check" INPUT_PATH="$git_repo" "$@"
}

run_analyze_case() {
    local case_name="$1"
    shift
    run_local_case "$case_name" INPUT_MODE="analyze" INPUT_PATH="$analyze_repo" "$@"
}

assert_exit_zero() {
    [ "$LAST_EXIT_CODE" -eq 0 ] || fail_assert "$1. Log: $(cat "$LAST_LOG_FILE")"
}

assert_exit_nonzero() {
    [ "$LAST_EXIT_CODE" -ne 0 ] || fail_assert "$1"
}

assert_summary_has() {
    grep -Fq "$1" "$LAST_SUMMARY_FILE" || fail_assert "$2"
}

assert_output_eq() {
    [ "$(read_output_key "$LAST_OUTPUT_FILE" "$1")" = "$2" ] || fail_assert "$3"
}

assert_raw_exit_nonzero() {
    [ "$(read_output_key "$LAST_OUTPUT_FILE" "exit-code")" != "0" ] || fail_assert "$1"
}

git_in_fixture() {
    git -C "$git_repo" "$@"
}

# ---------- Fixture 1: analyze workspace with deterministic large_file finding ----------
analyze_repo="${test_root}/analyze workspace"
mkdir -p "${analyze_repo}/src"

cat > "${analyze_repo}/reforge.toml" <<'TOML'
version = 2

[analysis]
enabled = ["codebase"]

[rules]
enable = [
  "reforge.codebase.large_file",
  "reforge.codebase.anti_gaming",
]
disable = []
enforce = []

[codebase]
max-file-lines = 10
TOML

cat > "${analyze_repo}/src/big.py" <<'PY'
def compute(x):
    a = x + 1
    b = a + 2
    c = b + 3
    d = c + 4
    e = d + 5
    f = e + 6
    g = f + 7
    h = g + 8
    i = h + 9
    j = i + 10
    k = j + 11
    return k
PY

# Case 1: analyze mode with JSON, SARIF, HTML, step summary, space in path, and quoted extra-args
out_json="${test_root}/out/report.json"
out_sarif="${test_root}/out/report.sarif"
out_html="${test_root}/out/report.html"
run_analyze_case "analyze-full" \
    INPUT_ANALYSIS="$ANALYSIS_CODEBASE" \
    INPUT_JSON_FILE="$out_json" \
    INPUT_SARIF_FILE="$out_sarif" \
    INPUT_HTML_FILE="$out_html" \
    INPUT_EXTRA_ARGS="--ignore-path 'nonexistent dir/*' --ignore-path \"\$(echo_not_eval)\""

assert_exit_zero "analyze-full should exit 0"
assert_output_eq "exit-code" "0" "analyze-full exit-code mismatch"
findings_cnt="$(read_output_key "$LAST_OUTPUT_FILE" "findings-count")"
[ "${findings_cnt:-0}" -ge 1 ] || fail_assert "analyze-full should report >= 1 finding, got '${findings_cnt}'"
assert_output_eq "json-file" "$out_json" "analyze-full json-file output mismatch"
assert_output_eq "sarif-file" "$out_sarif" "analyze-full sarif-file output mismatch"
assert_output_eq "html-file" "$out_html" "analyze-full html-file output mismatch"
[ -s "$out_json" ] && [ -s "$out_sarif" ] && [ -s "$out_html" ] || fail_assert "analyze-full missing output files"
grep -q '"schema_version": 27' "$out_json" || fail_assert "JSON report must be schema 27"
grep -q '"version": "2.1.0"' "$out_sarif" || fail_assert "SARIF report must be 2.1.0"
grep -q 'reforge-report-data' "$out_html" || fail_assert "HTML report must embed payload"
assert_summary_has '## Reforge (`analyze`)' "Step summary missing analyze heading"
assert_summary_has '### Coverage receipts' "Step summary missing coverage receipts"
assert_summary_has 'reforge.codebase.large_file' "Step summary missing large_file finding"
printf '%s\n' '[PASS] Case 1: analyze mode with JSON, SARIF, HTML, step summary, and safe quoting'

# Case 2: analyze mode with failing gate (blocking vs advisory)
gate_sarif="${test_root}/out/gate.sarif"
run_analyze_case "analyze-gate-fail" \
    INPUT_ANALYSIS="$ANALYSIS_CODEBASE" \
    INPUT_GATE="all" \
    INPUT_GATE_RULES="reforge.codebase.large_file" \
    INPUT_SARIF_FILE="$gate_sarif" \
    INPUT_ADVISORY="$BOOL_FALSE"

assert_exit_nonzero "analyze-gate-fail should exit non-zero"
assert_raw_exit_nonzero "analyze-gate-fail output exit-code should be non-zero"
[ -s "$gate_sarif" ] || fail_assert "SARIF should still be emitted on gate failure"
assert_summary_has '`FAIL`' "Step summary should report FAIL"

run_analyze_case "analyze-gate-advisory" \
    INPUT_ANALYSIS="$ANALYSIS_CODEBASE" \
    INPUT_GATE="all" \
    INPUT_GATE_RULES="reforge.codebase.large_file" \
    INPUT_ADVISORY="true"

assert_exit_zero "analyze-gate-advisory should exit 0"
assert_raw_exit_nonzero "analyze-gate-advisory should preserve raw non-zero exit-code"
assert_summary_has 'FAIL (advisory)' "Step summary should report FAIL (advisory)"
printf '%s\n' '[PASS] Case 2: analyze gate failure and advisory mode'

# Case 3: analyze mode with analysis=both and default temp JSON
run_analyze_case "analyze-both" INPUT_ANALYSIS="both"

assert_exit_zero "analyze-both should exit 0"
default_json="$(read_output_key "$LAST_OUTPUT_FILE" "json-file")"
[ -s "$default_json" ] || fail_assert "Default temp json-file should exist"
assert_summary_has '`codebase`' "Step summary missing codebase coverage"
assert_summary_has '`dataflow`' "Step summary missing dataflow coverage"
printf '%s\n' '[PASS] Case 3: analyze both (codebase + dataflow) with default temp JSON'

# ---------- Fixture 2: temp git repo for check mode ----------
git_repo="${test_root}/check-git-repo"
mkdir -p "${git_repo}/src"
git_in_fixture init -q
git_in_fixture config user.email "ci@example.com"
git_in_fixture config user.name "Reforge CI"
cp "${analyze_repo}/reforge.toml" "${git_repo}/reforge.toml"
printf 'def ok(x):\n    return x + 1\n' > "${git_repo}/src/clean.py"
git_in_fixture add .
git_in_fixture commit -q -m "initial clean commit"
base_sha="$(git_in_fixture show -s --format=%H HEAD)"

# Case 4: check mode on clean git repo
run_check_case "check-clean"
assert_exit_zero "check-clean should exit 0"
assert_output_eq "findings-count" "0" "check-clean should have 0 findings"
assert_summary_has '`PASS`' "check-clean summary should report PASS"
printf '%s\n' '[PASS] Case 4: check mode on clean git repo'

# Case 5: check mode on dirty working-tree change (blocking + advisory)
cp "${analyze_repo}/src/big.py" "${git_repo}/src/dirty.py"
run_check_case "check-dirty-fail" INPUT_ADVISORY="$BOOL_FALSE"
assert_exit_nonzero "check-dirty-fail should fail on dirty oversized file"
[ "$(read_output_key "$LAST_OUTPUT_FILE" "findings-count")" -ge 1 ] || fail_assert "check-dirty-fail should report >= 1 finding"
assert_summary_has 'reforge.codebase.large_file' "check-dirty-fail summary missing rule"
assert_summary_has 'src/dirty.py' "check-dirty-fail summary missing file location"

run_check_case "check-dirty-advisory" INPUT_ADVISORY="true"
assert_exit_zero "check-dirty-advisory should exit 0"
assert_raw_exit_nonzero "check-dirty-advisory should preserve raw non-zero exit-code"
assert_summary_has 'FAIL (advisory)' "check-dirty-advisory summary missing FAIL (advisory)"
rm -f "${git_repo}/src/dirty.py"
printf '%s\n' '[PASS] Case 5: check mode on dirty working-tree change (blocking + advisory)'

# Case 6: check mode anti-gaming config_tampering guard + allow-config-changes
sed 's/max-file-lines = 10/max-file-lines = 999/' "${analyze_repo}/reforge.toml" > "${git_repo}/reforge.toml"
run_check_case "check-config-tamper" INPUT_ALLOW_CONFIG_CHANGES="$BOOL_FALSE"
assert_exit_nonzero "check-config-tamper should block weakening reforge.toml"
assert_summary_has 'reforge.anti_gaming.config_tampering' "check-config-tamper should report config_tampering"

run_check_case "check-config-allow" INPUT_ALLOW_CONFIG_CHANGES="true"
assert_exit_zero "check-config-allow should pass"
assert_output_eq "findings-count" "0" "check-config-allow should report 0 findings"
cp "${analyze_repo}/reforge.toml" "${git_repo}/reforge.toml"
printf '%s\n' '[PASS] Case 6: check mode anti-gaming config_tampering guard and allow-config-changes'

# Case 7: check mode PR auto-diff (<base_sha>...HEAD) and shallow-clone graceful fallback
cp "${analyze_repo}/src/big.py" "${git_repo}/src/pr_change.py"
git_in_fixture add src/pr_change.py
git_in_fixture commit -q -m "add oversized pr file"

run_check_case "check-pr-autodiff" \
    INPUT_ADVISORY="true" \
    GITHUB_EVENT_NAME="pull_request" \
    REFORGE_PR_BASE_SHA="$base_sha"

assert_exit_zero "check-pr-autodiff (advisory) should exit 0"
assert_raw_exit_nonzero "check-pr-autodiff should detect finding in PR diff"
pr_json_file="$(read_output_key "$LAST_OUTPUT_FILE" "json-file")"
grep -Fq "\"diff:${base_sha}...HEAD\"" "$pr_json_file" || fail_assert "PR auto-diff scope mismatch"

run_check_case "check-pr-shallow-fallback" \
    GITHUB_EVENT_NAME="pull_request" \
    REFORGE_PR_BASE_SHA="deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"

assert_exit_zero "check-pr-shallow-fallback should gracefully fall back on clean tree"
grep -Fq '::warning::' "$LAST_LOG_FILE" || fail_assert "check-pr-shallow-fallback should emit warning"
printf '%s\n' '[PASS] Case 7: check mode PR auto-diff and shallow-clone fallback'

# Case 8: verified offline release download + tampered SHA256SUMS rejection
platform=""
architecture=""
case "$(uname -s)" in
    Linux) platform="linux" ;;
    Darwin) platform="macos" ;;
esac
case "$(uname -m)" in
    x86_64|amd64) architecture="x86_64" ;;
    arm64|aarch64) architecture="aarch64" ;;
esac

if [ -n "$platform" ] && [ -n "$architecture" ]; then
    asset="reforge-${platform}-${architecture}.tar.gz"
    release_dir="${test_root}/releases/${release_tag}"
    pkg_dir="${test_root}/pkg"
    mkdir -p "$release_dir" "$pkg_dir"
    cp "$reforge_bin" "${pkg_dir}/reforge"
    chmod +x "${pkg_dir}/reforge"
    tar -czf "${release_dir}/${asset}" -C "$pkg_dir" .
    if command -v sha256sum >/dev/null 2>&1; then
        checksum="$(sha256sum "${release_dir}/${asset}" | awk '{print $1}')"
    else
        checksum="$(shasum -a 256 "${release_dir}/${asset}" | awk '{print $1}')"
    fi
    printf '%s  %s\n' "$checksum" "$asset" > "${release_dir}/SHA256SUMS"

    run_action_case "download-verified" \
        INPUT_MODE="$MODE_CHECK" \
        INPUT_PATH="$git_repo" \
        INPUT_VERSION="$release_tag" \
        INPUT_RELEASE_BASE_URL="file://${test_root}/releases" \
        INPUT_STEP_SUMMARY="$BOOL_FALSE"

    assert_exit_zero "download-verified should pass"
    dl_bin="$(read_output_key "$LAST_OUTPUT_FILE" "binary-path")"
    [ -x "$dl_bin" ] || fail_assert "download-verified should emit executable binary-path"

    printf '%s  %s\n' '0000000000000000000000000000000000000000000000000000000000000000' "$asset" > "${release_dir}/SHA256SUMS"
    run_action_case "download-tampered" \
        INPUT_MODE="$MODE_CHECK" \
        INPUT_PATH="$git_repo" \
        INPUT_VERSION="$release_tag" \
        INPUT_RELEASE_BASE_URL="file://${test_root}/releases" \
        INPUT_STEP_SUMMARY="$BOOL_FALSE"

    assert_exit_nonzero "download-tampered must fail on SHA-256 mismatch"
    grep -Fq 'SHA-256 verification failed' "$LAST_LOG_FILE" || fail_assert "download-tampered should report SHA-256 verification error"
    printf '%s\n' '[PASS] Case 8: verified release download and tampered SHA256SUMS rejection'
fi

printf '%s\n' 'github action tests passed'
