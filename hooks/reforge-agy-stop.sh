#!/usr/bin/env sh
# Antigravity (agy) native Stop hook.
# Receives camelCase protojson on stdin (cwd, continuationActive, terminationReason, ...)
# and emits strict protojson on stdout: {} or {"decision":"continue","reason":"..."}.
# Guards on continuationActive == true and terminationReason != "NO_TOOL_CALL" to never loop,
# and fails open with {} when reforge/git is missing, cwd is invalid, or no files changed.
set -u

HOOK_DIR=$(CDPATH= cd "$(dirname "$0")" && pwd -P)
# shellcheck source=stop-common.sh
. "$HOOK_DIR/stop-common.sh"

fail_open() {
    printf '{}\n'
    exit 0
}

payload=$(cat 2>/dev/null || true)
[ -n "$payload" ] || fail_open

continuation_active=$(json_top_field "$payload" "continuationActive" 2>/dev/null || true)
[ "$continuation_active" != "true" ] || fail_open

termination_reason=$(json_top_field "$payload" "terminationReason" 2>/dev/null || true)
[ "$termination_reason" = "NO_TOOL_CALL" ] || fail_open

target_dir=$(json_top_field "$payload" "cwd" 2>/dev/null || true)
[ -n "$target_dir" ] && [ -d "$target_dir" ] || fail_open

has_dirty_git_worktree "$target_dir" || fail_open

reason_json=$(run_stop_check_reason "$target_dir") || fail_open
printf '{"decision":"continue","reason":"%s"}\n' "$reason_json"
exit 0
