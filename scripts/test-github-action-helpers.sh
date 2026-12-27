#!/usr/bin/env bash
# Helper functions sourced by scripts/test-github-action.sh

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

