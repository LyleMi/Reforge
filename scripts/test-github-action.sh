#!/usr/bin/env bash
set -euo pipefail

repo_root="$(CDPATH= cd "$(dirname "$0")/.." && pwd -P)"
action_script="${repo_root}/scripts/action-run.sh"
MODE_CHECK="check"
MODE_ANALYZE="analyze"
ANALYSIS_CODEBASE="codebase"
BOOL_TRUE="true"
BOOL_FALSE="false"

stub_only=0
if [ "${1:-}" = "--stub-only" ]; then
    stub_only=1
fi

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

tmp_base="${TMPDIR:-/tmp}"
tmp_base="${tmp_base%/}"
test_root="$(mktemp -d "${tmp_base}/reforge-action-test.XXXXXX")"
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
        unset REFORGE_PR_BASE_SHA REFORGE_LATEST_VERSION REFORGE_LATEST_URL GITHUB_EVENT_NAME GITHUB_EVENT_PATH
        export RUNNER_TEMP="${case_dir}/runner-temp"
        export GITHUB_OUTPUT="$LAST_OUTPUT_FILE"
        export GITHUB_STEP_SUMMARY="$LAST_SUMMARY_FILE"
        for kv in "$@"; do export "$kv"; done
        "${BASH:-bash}" "$action_script"
    ) >"$LAST_LOG_FILE" 2>&1
    LAST_EXIT_CODE=$?
    set -e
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

if [ "$stub_only" -eq 0 ]; then
    reforge_bin="$(find_reforge_binary)"
    ver_line="$("$reforge_bin" --version)"
    case "$ver_line" in
        reforge\ *) cli_version="${ver_line#reforge }" ;;
        *) printf 'error: unexpected reforge --version output: %s\n' "$ver_line" >&2; exit 1 ;;
    esac
    release_tag="v${cli_version}"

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
fi

# ---------- Case 9: Single-scan sidecar flags verification via fake reforge stub ----------
stub_workspace="${test_root}/stub-workspace"
stub_dir="${test_root}/stub-bin"
stub_log="${test_root}/stub-invocations.log"
mkdir -p "$stub_workspace" "$stub_dir"

cat > "${stub_dir}/reforge" <<'STUBEOF'
#!/usr/bin/env sh
set -eu
if [ "${1:-}" = "--version" ]; then
    printf '%s\n' 'reforge 0.4.0'
    exit 0
fi
printf '%s\n' "$*" >> "${STUB_INVOCATIONS_LOG}"
subcmd="${1:-}"
shift || true

out_format=""
out_file=""
json_out=""
sarif_out=""
html_out=""
has_gate=0

while [ "$#" -gt 0 ]; do
    case "$1" in
        --output) out_format="${2:-}"; shift 2 ;;
        --output-file) out_file="${2:-}"; shift 2 ;;
        --json-output) json_out="${2:-}"; shift 2 ;;
        --sarif-output) sarif_out="${2:-}"; shift 2 ;;
        --html-output) html_out="${2:-}"; shift 2 ;;
        --gate) has_gate=1; shift 2 ;;
        *) shift ;;
    esac
done

if [ "${STUB_BEHAVIOR:-ok}" = "crash" ]; then
    printf 'simulated crash\n' >&2
    exit 1
fi

write_json_file() {
    target="$1"
    [ -n "$target" ] || return 0
    mkdir -p "$(dirname "$target")"
    if [ "$subcmd" = "check" ]; then
        cnt="${STUB_FINDINGS:-0}"
        st="pass"
        [ "$cnt" -eq 0 ] || st="fail"
        printf '{"status":"%s","scope":"working-tree","changed_files":[],"finding_count":%s,"skipped_preexisting":0,"findings":[]}\n' "$st" "$cnt" > "$target"
    else
        cnt="${STUB_FINDINGS:-1}"
        printf '{"schema_version":27,"summary":{"scanned_files":1,"issue_count":%s},"suppression":{"evidence_count":0},"coverage":{"codebase":{"status":"observed","scanned_files":1,"languages":{},"rules":{},"limitations":[]}},"issues":[]}\n' "$cnt" > "$target"
    fi
}

if [ -n "$out_file" ]; then
    mkdir -p "$(dirname "$out_file")"
    if [ "$out_format" = "json" ]; then
        write_json_file "$out_file"
    else
        printf 'stub human output\n' > "$out_file"
    fi
fi
if [ -n "$json_out" ]; then
    write_json_file "$json_out"
fi
if [ -n "$sarif_out" ]; then
    mkdir -p "$(dirname "$sarif_out")"
    printf '{"version":"2.1.0","runs":[{"results":[]}]}\n' > "$sarif_out"
fi
if [ -n "$html_out" ]; then
    mkdir -p "$(dirname "$html_out")"
    printf '<html><script id="reforge-report-data">{}</script></html>\n' > "$html_out"
fi

if [ "$has_gate" -eq 1 ] || [ "${STUB_EXIT_CODE:-0}" -ne 0 ]; then
    exit "${STUB_EXIT_CODE:-1}"
fi
exit 0
STUBEOF
chmod +x "${stub_dir}/reforge"

stub_json="${test_root}/stub-out/report.json"
stub_sarif="${test_root}/stub-out/report.sarif"
stub_html="${test_root}/stub-out/report.html"
: > "$stub_log"
run_action_case "stub-single-scan" \
    INPUT_MODE="$MODE_ANALYZE" \
    INPUT_PATH="$stub_workspace" \
    INPUT_ANALYSIS="$ANALYSIS_CODEBASE" \
    INPUT_JSON_FILE="$stub_json" \
    INPUT_SARIF_FILE="$stub_sarif" \
    INPUT_HTML_FILE="$stub_html" \
    INPUT_BINARY_PATH="${stub_dir}/reforge" \
    INPUT_STEP_SUMMARY="$BOOL_TRUE" \
    STUB_INVOCATIONS_LOG="$stub_log" \
    STUB_FINDINGS="2"

assert_exit_zero "stub-single-scan should exit 0"
inv_count="$(wc -l < "$stub_log" | tr -d ' ')"
[ "$inv_count" -eq 1 ] || fail_assert "Expected exactly 1 reforge analyze invocation for JSON+SARIF+HTML, got ${inv_count}. Log: $(cat "$stub_log")"
grep -Fq -- '--reproducible' "$stub_log" || fail_assert "Single-scan invocation missing --reproducible"
grep -Fq -- "--sarif-output ${stub_sarif}" "$stub_log" || fail_assert "Single-scan invocation missing --sarif-output"
grep -Fq -- "--html-output ${stub_html}" "$stub_log" || fail_assert "Single-scan invocation missing --html-output"
assert_output_eq "json-file" "$stub_json" "stub-single-scan json-file mismatch"
assert_output_eq "sarif-file" "$stub_sarif" "stub-single-scan sarif-file mismatch"
assert_output_eq "html-file" "$stub_html" "stub-single-scan html-file mismatch"
assert_output_eq "findings-count" "2" "stub-single-scan findings-count mismatch"

# Custom --output in extra-args must switch JSON to --json-output and still run ONCE
stub_human="${test_root}/stub-out/custom.txt"
stub_json2="${test_root}/stub-out/report2.json"
stub_sarif2="${test_root}/stub-out/report2.sarif"
stub_html2="${test_root}/stub-out/report2.html"
: > "$stub_log"
run_action_case "stub-custom-output" \
    INPUT_MODE="$MODE_ANALYZE" \
    INPUT_PATH="$stub_workspace" \
    INPUT_ANALYSIS="$ANALYSIS_CODEBASE" \
    INPUT_JSON_FILE="$stub_json2" \
    INPUT_SARIF_FILE="$stub_sarif2" \
    INPUT_HTML_FILE="$stub_html2" \
    INPUT_EXTRA_ARGS="--output human --output-file '${stub_human}'" \
    INPUT_BINARY_PATH="${stub_dir}/reforge" \
    INPUT_STEP_SUMMARY="$BOOL_TRUE" \
    STUB_INVOCATIONS_LOG="$stub_log" \
    STUB_FINDINGS="1"

assert_exit_zero "stub-custom-output should exit 0"
inv_count="$(wc -l < "$stub_log" | tr -d ' ')"
[ "$inv_count" -eq 1 ] || fail_assert "Expected exactly 1 reforge analyze invocation with custom --output, got ${inv_count}"
grep -Fq -- "--json-output ${stub_json2}" "$stub_log" || fail_assert "Custom --output run missing --json-output"
[ -s "$stub_human" ] && [ -s "$stub_json2" ] && [ -s "$stub_sarif2" ] && [ -s "$stub_html2" ] || fail_assert "Custom --output run missing generated files"

# Gate failure with sidecars must still invoke reforge ONCE and respect advisory
stub_gate_sarif="${test_root}/stub-out/gate.sarif"
stub_gate_html="${test_root}/stub-out/gate.html"
: > "$stub_log"
run_action_case "stub-gate-advisory" \
    INPUT_MODE="$MODE_ANALYZE" \
    INPUT_PATH="$stub_workspace" \
    INPUT_ANALYSIS="$ANALYSIS_CODEBASE" \
    INPUT_GATE="all" \
    INPUT_SARIF_FILE="$stub_gate_sarif" \
    INPUT_HTML_FILE="$stub_gate_html" \
    INPUT_ADVISORY="$BOOL_TRUE" \
    INPUT_BINARY_PATH="${stub_dir}/reforge" \
    INPUT_STEP_SUMMARY="$BOOL_TRUE" \
    STUB_INVOCATIONS_LOG="$stub_log" \
    STUB_FINDINGS="3" \
    STUB_EXIT_CODE="1"

assert_exit_zero "stub-gate-advisory should exit 0"
inv_count="$(wc -l < "$stub_log" | tr -d ' ')"
[ "$inv_count" -eq 1 ] || fail_assert "Expected exactly 1 invocation on gate failure with sidecars, got ${inv_count}"
assert_raw_exit_nonzero "stub-gate-advisory should preserve raw non-zero exit code"
assert_output_eq "sarif-file" "$stub_gate_sarif" "stub-gate-advisory sarif-file mismatch"
assert_output_eq "html-file" "$stub_gate_html" "stub-gate-advisory html-file mismatch"
printf '%s\n' '[PASS] Case 9: single-scan multi-format sidecar invocation verified (1 scan per run)'

# ---------- Case 10: Graceful degradation when neither python nor jq is installed ----------
no_py_path=""
case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*)
        if ! PATH="/usr/bin:/bin" command -v python3 >/dev/null 2>&1 \
            && ! PATH="/usr/bin:/bin" command -v python >/dev/null 2>&1 \
            && ! PATH="/usr/bin:/bin" command -v jq >/dev/null 2>&1; then
            no_py_path="/usr/bin:/bin"
        fi
        ;;
    *)
        no_py_bin="${test_root}/no-py-bin"
        mkdir -p "$no_py_bin"
        for tool in sh bash awk tr grep cat mkdir dirname basename mktemp rm git sed cp chmod env wc; do
            tool_path="$(command -v "$tool" 2>/dev/null || true)"
            if [ -n "$tool_path" ]; then
                ln -sf "$tool_path" "${no_py_bin}/${tool}" 2>/dev/null || true
            fi
        done
        if [ -L "${no_py_bin}/bash" ] \
            && ! PATH="$no_py_bin" command -v python3 >/dev/null 2>&1 \
            && ! PATH="$no_py_bin" command -v python >/dev/null 2>&1 \
            && ! PATH="$no_py_bin" command -v jq >/dev/null 2>&1; then
            no_py_path="$no_py_bin"
        fi
        ;;
esac

if [ -n "$no_py_path" ]; then
    no_py_json="${test_root}/no-py-out/clean.json"
    : > "$stub_log"
    run_action_case "no-py-clean" \
        PATH="$no_py_path" \
        INPUT_MODE="$MODE_CHECK" \
        INPUT_PATH="$stub_workspace" \
        INPUT_JSON_FILE="$no_py_json" \
        INPUT_BINARY_PATH="${stub_dir}/reforge" \
        INPUT_STEP_SUMMARY="$BOOL_TRUE" \
        STUB_INVOCATIONS_LOG="$stub_log" \
        STUB_FINDINGS="0" \
        STUB_EXIT_CODE="0"

    assert_exit_zero "no-py-clean must exit 0 without python or jq"
    assert_output_eq "json-file" "$no_py_json" "no-py-clean must emit json-file output"
    assert_output_eq "findings-count" "0" "no-py-clean findings-count mismatch"
    assert_summary_has '`PASS`' "no-py-clean summary must report PASS (not ERROR)"
    grep -Fq '::warning::' "$LAST_LOG_FILE" || fail_assert "no-py-clean should warn about missing python/jq"

    no_py_adv_json="${test_root}/no-py-out/adv.json"
    run_action_case "no-py-advisory" \
        PATH="$no_py_path" \
        INPUT_MODE="$MODE_CHECK" \
        INPUT_PATH="$stub_workspace" \
        INPUT_JSON_FILE="$no_py_adv_json" \
        INPUT_ADVISORY="$BOOL_TRUE" \
        INPUT_BINARY_PATH="${stub_dir}/reforge" \
        INPUT_STEP_SUMMARY="$BOOL_TRUE" \
        STUB_INVOCATIONS_LOG="$stub_log" \
        STUB_FINDINGS="2" \
        STUB_EXIT_CODE="1"

    assert_exit_zero "no-py-advisory must honor advisory=true without python or jq"
    assert_raw_exit_nonzero "no-py-advisory should preserve raw non-zero exit-code"
    assert_output_eq "findings-count" "2" "no-py-advisory findings-count mismatch"
    assert_output_eq "json-file" "$no_py_adv_json" "no-py-advisory must emit json-file output"
    assert_summary_has 'FAIL (advisory)' "no-py-advisory summary must report FAIL (advisory)"

    # Operational crash with no valid JSON must still fail closed even with advisory=true
    run_action_case "no-py-crash" \
        PATH="$no_py_path" \
        INPUT_MODE="$MODE_CHECK" \
        INPUT_PATH="$stub_workspace" \
        INPUT_ADVISORY="$BOOL_TRUE" \
        INPUT_BINARY_PATH="${stub_dir}/reforge" \
        INPUT_STEP_SUMMARY="$BOOL_TRUE" \
        STUB_INVOCATIONS_LOG="$stub_log" \
        STUB_BEHAVIOR="crash"

    assert_exit_nonzero "no-py-crash must fail closed when no valid JSON report was written"
    assert_output_eq "json-file" "" "no-py-crash must not emit empty json-file"
    printf '%s\n' '[PASS] Case 10: graceful degradation without python or jq (clean, advisory, and crash fail-closed)'
fi

printf '%s\n' 'github action tests passed'
