#!/usr/bin/env sh
# Shared helpers for Reforge agent Stop hooks (POSIX sh, zero extra dependencies).

json_top_field() {
    printf '%s\n' "$1" | awk -v target="$2" -f "$HOOK_DIR/json-top-field.awk"
}

json_escape() {
    awk -f "$HOOK_DIR/json-escape.awk"
}

has_dirty_git_worktree() {
    target=$1
    command -v reforge >/dev/null 2>&1 || return 1
    command -v git >/dev/null 2>&1 || return 1
    git -C "$target" status --porcelain >/dev/null 2>&1 || return 1
    dirty=$(git -C "$target" status --porcelain 2>/dev/null || true)
    [ -n "$dirty" ]
}

run_stop_check_reason() {
    target=$1
    check_status=0
    check_output=$(reforge check "$target" 2>&1) || check_status=$?
    [ "$check_status" -ne 0 ] || return 1

    case "$check_output" in
        *"unrecognized subcommand 'check'"*|*"unknown subcommand"*)
            return 1
            ;;
    esac

    summary=$(printf '%s\n' "$check_output" | awk 'NR <= 25 { print } END { if (NR > 25) print "... (truncated; run `reforge check` for full output)" }')
    reason_raw="Reforge diff check failed. Address the structural or anti-gaming findings below before finishing (do not add bare waivers, weaken reforge.toml, or weaken tests):
$summary"
    printf '%s' "$reason_raw" | json_escape
}
