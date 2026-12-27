#!/usr/bin/env sh
# Claude Code (and DeepSeek Harness via @deepseek-ai/dsh-hooks-claude-code) Stop hook.
# Runs `reforge check` on dirty git worktrees before ending a turn.
# Guards against infinite loops via `stop_hook_active` and fails open when `reforge`
# or `git` is unavailable, or when there are no changed files.
set -u

HOOK_DIR=$(CDPATH= cd "$(dirname "$0")" && pwd -P)
# shellcheck source=stop-common.sh
. "$HOOK_DIR/stop-common.sh"

payload=$(cat 2>/dev/null || true)
cwd=""

if [ -n "$payload" ]; then
    stop_hook_active=$(json_top_field "$payload" "stop_hook_active" 2>/dev/null || true)
    [ "$stop_hook_active" != "true" ] || exit 0
    cwd=$(json_top_field "$payload" "cwd" 2>/dev/null || true)
fi

if [ -n "$cwd" ]; then
    [ -d "$cwd" ] || exit 0
    target_dir=$cwd
else
    target_dir=.
fi

has_dirty_git_worktree "$target_dir" || exit 0

reason_json=$(run_stop_check_reason "$target_dir") || exit 0
printf '{"decision":"block","reason":"%s"}\n' "$reason_json"
exit 0
