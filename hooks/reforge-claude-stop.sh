#!/usr/bin/env sh
# Claude Code (and DeepSeek Harness via @deepseek-ai/dsh-hooks-claude-code) Stop hook.
# Runs `reforge check` on dirty git worktrees before ending a turn.
# Guards against infinite loops via `stop_hook_active` and fails open when `reforge`
# or `git` is unavailable, or when there are no changed files.
set -u

json_top_field() {
    payload_text=$1
    target_key=$2
    printf '%s\n' "$payload_text" | awk -v target="$target_key" '
    function skip_ws(    c) {
        while (i <= n) {
            c = substr(buf, i, 1)
            if (c == " " || c == "\t" || c == "\r" || c == "\n") {
                i++
            } else {
                break
            }
        }
    }
    function read_str(    out, c, esc) {
        out = ""
        i++
        while (i <= n) {
            c = substr(buf, i, 1)
            if (c == "\"") {
                i++
                return out
            }
            if (c == "\\") {
                i++
                if (i > n) return out
                esc = substr(buf, i, 1)
                if (esc == "\"" || esc == "\\" || esc == "/") out = out esc
                else if (esc == "n") out = out "\n"
                else if (esc == "r") out = out "\r"
                else if (esc == "t") out = out "\t"
                else if (esc == "b") out = out "\b"
                else if (esc == "f") out = out "\f"
                else if (esc == "u") i += 4
                else out = out esc
                i++
                continue
            }
            out = out c
            i++
        }
        return out
    }
    function skip_val(    c, depth, in_str, ch) {
        skip_ws()
        if (i > n) return
        c = substr(buf, i, 1)
        if (c == "\"") {
            read_str()
            return
        }
        if (c == "{" || c == "[") {
            depth = 0
            in_str = 0
            while (i <= n) {
                ch = substr(buf, i, 1)
                if (in_str) {
                    if (ch == "\\") { i += 2; continue }
                    if (ch == "\"") in_str = 0
                } else {
                    if (ch == "\"") in_str = 1
                    else if (ch == "{" || ch == "[") depth++
                    else if (ch == "}" || ch == "]") {
                        depth--
                        if (depth == 0) { i++; return }
                    }
                }
                i++
            }
            return
        }
        while (i <= n) {
            ch = substr(buf, i, 1)
            if (ch == "," || ch == "}" || ch == "]" || ch == " " || ch == "\t" || ch == "\r" || ch == "\n") break
            i++
        }
    }
    { buf = buf $0 "\n" }
    END {
        n = length(buf)
        i = 1
        skip_ws()
        if (substr(buf, i, 1) != "{") exit 0
        i++
        while (i <= n) {
            skip_ws()
            c = substr(buf, i, 1)
            if (c == "}") break
            if (c == ",") { i++; continue }
            if (c != "\"") break
            k = read_str()
            skip_ws()
            if (substr(buf, i, 1) != ":") break
            i++
            skip_ws()
            if (k == target) {
                if (substr(buf, i, 1) == "\"") {
                    print read_str()
                } else {
                    tok = ""
                    while (i <= n) {
                        ch = substr(buf, i, 1)
                        if (ch == "," || ch == "}" || ch == "]" || ch == " " || ch == "\t" || ch == "\r" || ch == "\n") break
                        tok = tok ch
                        i++
                    }
                    print tok
                }
                exit 0
            }
            skip_val()
        }
    }
    '
}

json_escape() {
    awk '
    BEGIN { first = 1 }
    {
        if (!first) printf "%s", "\\n"
        first = 0
        len = length($0)
        for (idx = 1; idx <= len; idx++) {
            ch = substr($0, idx, 1)
            if (ch == "\\") printf "%s", "\\\\"
            else if (ch == "\"") printf "%s", "\\\""
            else if (ch == "\t") printf "%s", "\\t"
            else if (ch == "\r") { }
            else printf "%s", ch
        }
    }
    '
}

payload=$(cat 2>/dev/null || true)

if [ -n "$payload" ]; then
    stop_hook_active=$(json_top_field "$payload" "stop_hook_active" 2>/dev/null || true)
    if [ "$stop_hook_active" = "true" ]; then
        exit 0
    fi
    cwd=$(json_top_field "$payload" "cwd" 2>/dev/null || true)
else
    cwd=""
fi

if [ -n "$cwd" ]; then
    [ -d "$cwd" ] || exit 0
    target_dir=$cwd
else
    target_dir=.
fi

command -v reforge >/dev/null 2>&1 || exit 0
command -v git >/dev/null 2>&1 || exit 0
git -C "$target_dir" rev-parse --is-inside-work-tree >/dev/null 2>&1 || exit 0

dirty=$(git -C "$target_dir" status --porcelain 2>/dev/null || true)
[ -n "$dirty" ] || exit 0

check_status=0
check_output=$(reforge check "$target_dir" 2>&1) || check_status=$?
if [ "$check_status" -eq 0 ]; then
    exit 0
fi

case "$check_output" in
    *"unrecognized subcommand 'check'"*|*"unknown subcommand"*)
        exit 0
        ;;
esac

summary=$(printf '%s\n' "$check_output" | awk 'NR <= 25 { print } END { if (NR > 25) print "... (truncated; run `reforge check` for full output)" }')
reason_raw="Reforge diff check failed. Address the structural or anti-gaming findings below before finishing (do not add bare waivers, weaken reforge.toml, or weaken tests):
$summary"
reason_json=$(printf '%s' "$reason_raw" | json_escape)
printf '{"decision":"block","reason":"%s"}\n' "$reason_json"
exit 0
