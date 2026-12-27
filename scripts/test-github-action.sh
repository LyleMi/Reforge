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

RULE_LARGE_FILE="reforge.codebase.large_file"
# shellcheck source=scripts/test-github-action-helpers.sh
. "${repo_root}/scripts/test-github-action-helpers.sh"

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
    grep -q '"schema_version": 28' "$out_json" || fail_assert "JSON report must be schema 28"
    grep -q '"version": "2.1.0"' "$out_sarif" || fail_assert "SARIF report must be 2.1.0"
    grep -q 'reforge-report-data' "$out_html" || fail_assert "HTML report must embed payload"
    assert_summary_has "$RULE_LARGE_FILE" "Step summary missing large_file finding"
    printf '%s\n' '[PASS] Case 1: analyze mode with JSON, SARIF, HTML, step summary, and safe quoting'

    # Case 2: analyze mode with failing gate (blocking vs advisory)
    gate_sarif="${test_root}/out/gate.sarif"
    run_analyze_case "analyze-gate-fail" \
        INPUT_ANALYSIS="$ANALYSIS_CODEBASE" \
        INPUT_GATE="all" \
        INPUT_GATE_RULES="$RULE_LARGE_FILE" \
        INPUT_SARIF_FILE="$gate_sarif" \
        INPUT_ADVISORY="$BOOL_FALSE"

    assert_exit_nonzero "analyze-gate-fail should exit non-zero"
    assert_raw_exit_nonzero "analyze-gate-fail output exit-code should be non-zero"
    [ -s "$gate_sarif" ] || fail_assert "SARIF should still be emitted on gate failure"

    run_analyze_case "analyze-gate-advisory" \
        INPUT_ANALYSIS="$ANALYSIS_CODEBASE" \
        INPUT_GATE="all" \
        INPUT_GATE_RULES="$RULE_LARGE_FILE" \
        INPUT_ADVISORY="true"

    assert_exit_zero "analyze-gate-advisory should exit 0"
    assert_raw_exit_nonzero "analyze-gate-advisory should preserve raw non-zero exit-code"
    printf '%s\n' '[PASS] Case 2: analyze gate failure and advisory mode'

    # Case 3: analyze mode with analysis=both and default temp JSON
    run_analyze_case "analyze-both" INPUT_ANALYSIS="both"

    assert_exit_zero "analyze-both should exit 0"
    default_json="$(read_output_key "$LAST_OUTPUT_FILE" "json-file")"
    [ -s "$default_json" ] || fail_assert "Default temp json-file should exist"
    assert_summary_has 'codebase' "Step summary missing codebase coverage"
    assert_summary_has 'dataflow' "Step summary missing dataflow coverage"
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
    printf '%s\n' '[PASS] Case 4: check mode on clean git repo'

    # Case 5: check mode on dirty working-tree change (blocking + advisory)
    cp "${analyze_repo}/src/big.py" "${git_repo}/src/dirty.py"
    run_check_case "check-dirty-fail" INPUT_ADVISORY="$BOOL_FALSE"
    assert_exit_nonzero "check-dirty-fail should fail on dirty oversized file"
    [ "$(read_output_key "$LAST_OUTPUT_FILE" "findings-count")" -ge 1 ] || fail_assert "check-dirty-fail should report >= 1 finding"
    assert_summary_has "$RULE_LARGE_FILE" "check-dirty-fail summary missing rule"
    assert_summary_has 'src/dirty.py' "check-dirty-fail summary missing file location"

    run_check_case "check-dirty-advisory" INPUT_ADVISORY="true"
    assert_exit_zero "check-dirty-advisory should exit 0"
    assert_raw_exit_nonzero "check-dirty-advisory should preserve raw non-zero exit-code"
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

    # Case 7: check mode PR auto-diff (<base_sha>...HEAD) and shallow-clone FAIL-CLOSED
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

    run_check_case "check-pr-shallow-fail-closed" \
        GITHUB_EVENT_NAME="pull_request" \
        REFORGE_PR_BASE_SHA="deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"

    assert_exit_nonzero "check-pr-shallow-fail-closed MUST fail closed on shallow clone"
    grep -Fq 'fetch-depth: 0' "$LAST_LOG_FILE" || fail_assert "check-pr-shallow-fail-closed should tell user to set fetch-depth: 0"
    printf '%s\n' '[PASS] Case 7: check mode PR auto-diff and shallow-clone fail-closed'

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

# ---------- Case 9: Single-scan sidecars, native `reforge summary`, flag collision guards, shallow-clone fail-closed ----------
stub_workspace="${test_root}/stub-workspace"
stub_dir="${test_root}/stub-bin"
stub_log="${test_root}/stub-invocations.log"
mkdir -p "$stub_workspace" "$stub_dir"

git -C "$stub_workspace" init -q
git -C "$stub_workspace" config user.email "ci@example.com"
git -C "$stub_workspace" config user.name "Reforge CI"
printf 'ok\n' > "${stub_workspace}/a.txt"
git -C "$stub_workspace" add a.txt
git -C "$stub_workspace" commit -q -m "init"

cat > "${stub_dir}/reforge" <<'STUBEOF'
#!/usr/bin/env sh
set -eu
if [ "${1:-}" = "--version" ]; then
    printf '%s\n' 'reforge 0.5.0'
    exit 0
fi
printf '%s\n' "$*" >> "${STUB_INVOCATIONS_LOG}"
subcmd="${1:-}"
shift || true

if [ "$subcmd" = "summary" ]; then
    in_file=""
    mode_arg=""
    out_file=""
    cnt_file=""
    exit_code_arg="0"
    advisory_arg=0
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --input) in_file="${2:-}"; shift 2 ;;
            --mode) mode_arg="${2:-}"; shift 2 ;;
            --output-file) out_file="${2:-}"; shift 2 ;;
            --findings-count-file) cnt_file="${2:-}"; shift 2 ;;
            --exit-code) exit_code_arg="${2:-}"; shift 2 ;;
            --advisory) advisory_arg=1; shift ;;
            --analysis|--sarif-file|--html-file) shift 2 ;;
            *) shift ;;
        esac
    done
    [ -s "$in_file" ] || exit 2
    cnt="$(awk 'match($0, /"(finding_count|issue_count)":[0-9]+/) { s=substr($0, RSTART, RLENGTH); sub(/.*:/, "", s); print s; exit }' "$in_file")"
    [ -n "$cnt" ] || exit 2
    st="PASS"
    if [ "$exit_code_arg" -ne 0 ]; then
        if [ "$advisory_arg" -eq 1 ]; then st="FAIL (advisory)"; else st="FAIL"; fi
    fi
    if [ -n "$out_file" ]; then
        mkdir -p "$(dirname "$out_file")"
        printf '## Reforge (`%s`)\n\n- **Status:** `%s`\n- **Findings:** `%s`\n' "$mode_arg" "$st" "$cnt" > "$out_file"
    fi
    if [ -n "$cnt_file" ]; then
        mkdir -p "$(dirname "$cnt_file")"
        printf '%s\n' "$cnt" > "$cnt_file"
    fi
    exit 0
fi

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
    exit 2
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
        printf '{"schema_version":28,"summary":{"scanned_files":1,"issue_count":%s},"suppression":{"evidence_count":0},"coverage":{"codebase":{"status":"observed","scanned_files":1,"languages":{},"rules":{},"limitations":[]}},"issues":[]}\n' "$cnt" > "$target"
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
scan_count="$(grep -c '^analyze ' "$stub_log")"
summary_count="$(grep -c '^summary ' "$stub_log")"
[ "$scan_count" -eq 1 ] || fail_assert "Expected exactly 1 reforge analyze invocation, got ${scan_count}. Log: $(cat "$stub_log")"
[ "$summary_count" -eq 1 ] || fail_assert "Expected exactly 1 reforge summary invocation, got ${summary_count}. Log: $(cat "$stub_log")"
grep -Fq -- '--reproducible' "$stub_log" || fail_assert "Single-scan invocation missing --reproducible"
grep -Fq -- "--sarif-output ${stub_sarif}" "$stub_log" || fail_assert "Single-scan invocation missing --sarif-output"
grep -Fq -- "--html-output ${stub_html}" "$stub_log" || fail_assert "Single-scan invocation missing --html-output"
assert_output_eq "json-file" "$stub_json" "stub-single-scan json-file mismatch"
assert_output_eq "sarif-file" "$stub_sarif" "stub-single-scan sarif-file mismatch"
assert_output_eq "html-file" "$stub_html" "stub-single-scan html-file mismatch"
assert_output_eq "findings-count" "2" "stub-single-scan findings-count mismatch"
assert_summary_has '`PASS`' "stub-single-scan summary missing PASS"

# Check mode must pass --analysis codebase consistently
: > "$stub_log"
run_action_case "stub-check-analysis" \
    INPUT_MODE="$MODE_CHECK" \
    INPUT_PATH="$stub_workspace" \
    INPUT_ANALYSIS="$ANALYSIS_CODEBASE" \
    INPUT_BINARY_PATH="${stub_dir}/reforge" \
    INPUT_STEP_SUMMARY="$BOOL_TRUE" \
    STUB_INVOCATIONS_LOG="$stub_log" \
    STUB_FINDINGS="0"
assert_exit_zero "stub-check-analysis should exit 0"
grep -Fq -- '--analysis codebase' "$stub_log" || fail_assert "check mode must pass --analysis codebase consistently"

# Shallow-clone PR check must FAIL CLOSED even with stub
run_action_case "stub-shallow-fail-closed" \
    INPUT_MODE="$MODE_CHECK" \
    INPUT_PATH="$stub_workspace" \
    INPUT_BINARY_PATH="${stub_dir}/reforge" \
    GITHUB_EVENT_NAME="pull_request" \
    REFORGE_PR_BASE_SHA="deadbeefdeadbeefdeadbeefdeadbeefdeadbeef" \
    STUB_INVOCATIONS_LOG="$stub_log"
assert_exit_nonzero "stub-shallow-fail-closed MUST fail closed on unavailable PR base SHA"
grep -Fq 'fetch-depth: 0' "$LAST_LOG_FILE" || fail_assert "stub-shallow-fail-closed should mention fetch-depth: 0"

# Flag collision guards in extra-args
run_action_case "stub-collide-analysis" \
    INPUT_MODE="$MODE_CHECK" \
    INPUT_PATH="$stub_workspace" \
    INPUT_EXTRA_ARGS="--analysis dataflow" \
    INPUT_BINARY_PATH="${stub_dir}/reforge" \
    STUB_INVOCATIONS_LOG="$stub_log"
assert_exit_nonzero "extra-args --analysis collision must fail"

run_action_case "stub-collide-check-output" \
    INPUT_MODE="$MODE_CHECK" \
    INPUT_PATH="$stub_workspace" \
    INPUT_EXTRA_ARGS="--output human" \
    INPUT_BINARY_PATH="${stub_dir}/reforge" \
    STUB_INVOCATIONS_LOG="$stub_log"
assert_exit_nonzero "extra-args --output collision in check mode must fail"

# Custom --output in analyze extra-args switches JSON to --json-output and runs analyze ONCE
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
scan_count="$(grep -c '^analyze ' "$stub_log")"
[ "$scan_count" -eq 1 ] || fail_assert "Expected exactly 1 reforge analyze invocation with custom --output, got ${scan_count}"
grep -Fq -- "--json-output ${stub_json2}" "$stub_log" || fail_assert "Custom --output run missing --json-output"
[ -s "$stub_human" ] && [ -s "$stub_json2" ] && [ -s "$stub_sarif2" ] && [ -s "$stub_html2" ] || fail_assert "Custom --output run missing generated files"

# Gate failure (exit 1) with advisory=true passes; operational crash (exit 2) with advisory=true FAILS CLOSED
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
assert_raw_exit_nonzero "stub-gate-advisory should preserve raw non-zero exit code"
assert_summary_has 'FAIL (advisory)' "stub-gate-advisory missing FAIL (advisory)"

run_action_case "stub-exit2-fail-closed" \
    INPUT_MODE="$MODE_CHECK" \
    INPUT_PATH="$stub_workspace" \
    INPUT_ADVISORY="$BOOL_TRUE" \
    INPUT_BINARY_PATH="${stub_dir}/reforge" \
    INPUT_STEP_SUMMARY="$BOOL_TRUE" \
    STUB_INVOCATIONS_LOG="$stub_log" \
    STUB_BEHAVIOR="crash"
assert_exit_nonzero "exit 2 operational error MUST fail closed even when advisory=true"
assert_output_eq "json-file" "" "exit 2 crash must not emit empty json-file"

# Verify GITHUB_TOKEN host restriction in action/binary.sh
token_check_bin="${test_root}/check-binary-token.sh"
printf 'to_lower() { printf "%%s" "$1" | tr "[:upper:]" "[:lower:]"; }\n' > "$token_check_bin"
sed -n '/^should_send_github_token()/,/^}/p' "${repo_root}/scripts/action/binary.sh" >> "$token_check_bin"
bash -c "
    . '$token_check_bin'
    should_send_github_token 'https://github.com/LyleMi/Reforge/releases/latest'
    should_send_github_token 'http://127.0.0.1:8080/releases/latest'
    should_send_github_token 'http://localhost:8080/releases/latest'
    ! should_send_github_token 'http://github.com/LyleMi/Reforge/releases/latest'
    ! should_send_github_token 'https://mirror.example.com/releases/latest'
    ! should_send_github_token 'https://github.com@evil.example.com/releases/latest'
"

printf '%s\n' '[PASS] Case 9: single-scan sidecars, native reforge summary, shallow-clone fail-closed, collision guards, and token scoping'
printf '%s\n' 'github action tests passed'
