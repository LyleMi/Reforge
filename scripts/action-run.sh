#!/usr/bin/env bash
set -euo pipefail

# Reforge GitHub Action runner for Linux and macOS (bash 3.2+ compatible).
# All inputs are consumed exclusively from environment variables to prevent
# expression/shell injection.

ACTION_SCRIPT_DIR="$(CDPATH= cd "$(dirname "$0")" && pwd -P)"
ANALYSIS_CODEBASE="codebase"
ANALYSIS_DATAFLOW="dataflow"
FLAG_REPRODUCIBLE="--reproducible"
FLAG_ANALYSIS="--analysis"
GIT_REV_PARSE="rev-parse"

die() { printf '::error::%s\n' "$*" >&2; exit 1; }
warn() { printf '::warning::%s\n' "$*" >&2; }
info() { printf '%s\n' "$*"; }
to_lower() { printf '%s' "$1" | tr '[:upper:]' '[:lower:]'; }

trim() {
    local val="$1"
    val="${val#"${val%%[![:space:]]*}"}"
    val="${val%"${val##*[![:space:]]}"}"
    printf '%s' "$val"
}

parse_bool() {
    local name="$1"
    local raw
    raw="$(to_lower "$(trim "$2")")"
    case "$raw" in
        true|1|yes) printf '1' ;;
        false|0|no|'') printf '0' ;;
        *) die "Invalid boolean value for ${name}: '$2' (expected 'true' or 'false')" ;;
    esac
}

is_enabled() { [ "$1" = "1" ]; }
is_check_mode() { [ "$action_mode" = "check" ]; }

resolve_abs_path() {
    local target="$1"
    if [ -d "$target" ]; then
        (cd "$target" && pwd -P)
        return
    fi
    local dir base
    dir="$(dirname "$target")"
    base="$(basename "$target")"
    if [ -d "$dir" ]; then
        printf '%s/%s' "$(cd "$dir" && pwd -P)" "$base"
    else
        printf '%s' "$target"
    fi
}

write_github_output() {
    local key="$1"
    local val="$2"
    [ -n "${GITHUB_OUTPUT:-}" ] || return 0
    val="${val//$'\r'/}"
    val="${val//$'\n'/}"
    printf '%s=%s\n' "$key" "$val" >> "$GITHUB_OUTPUT"
}

# Pure-bash quote-aware argument splitter (never invokes eval or shell expansion).
EXTRA_ARGS_ARR=()
flush_extra_token() {
    if [ "$split_has_token" -eq 1 ]; then
        EXTRA_ARGS_ARR+=("$split_token")
        split_token=""
        split_has_token=0
    fi
}

consume_normal_char() {
    local input="$1" len="$2" ch="$3"
    case "$ch" in
        ' '|$'\t'|$'\n'|$'\r') flush_extra_token ;;
        "'") split_state="single"; split_has_token=1 ;;
        '"') split_state="double"; split_has_token=1 ;;
        '\')
            if [ $((split_idx + 1)) -lt "$len" ]; then
                split_idx=$((split_idx + 1))
                split_token+="${input:split_idx:1}"
            else
                split_token+='\'
            fi
            split_has_token=1
            ;;
        *) split_token+="$ch"; split_has_token=1 ;;
    esac
}

consume_single_char() {
    if [ "$1" = "'" ]; then
        split_state="normal"
    else
        split_token+="$1"
    fi
}

consume_double_char() {
    local input="$1" len="$2" ch="$3"
    if [ "$ch" = '"' ]; then
        split_state="normal"
        return
    fi
    if [ "$ch" = '\' ] && [ $((split_idx + 1)) -lt "$len" ]; then
        local next="${input:split_idx+1:1}"
        case "$next" in
            '"'|'\'|'$'|'`')
                split_idx=$((split_idx + 1))
                split_token+="$next"
                return
                ;;
        esac
    fi
    split_token+="$ch"
}

split_extra_args() {
    local input="$1" len="${#1}" ch
    split_idx=0
    split_state="normal"
    split_token=""
    split_has_token=0
    EXTRA_ARGS_ARR=()

    while [ "$split_idx" -lt "$len" ]; do
        ch="${input:split_idx:1}"
        case "$split_state" in
            normal) consume_normal_char "$input" "$len" "$ch" ;;
            single) consume_single_char "$ch" ;;
            double) consume_double_char "$input" "$len" "$ch" ;;
        esac
        split_idx=$((split_idx + 1))
    done

    [ "$split_state" = "normal" ] || die "Unterminated quote in extra-args"
    flush_extra_token
}

GATE_RULES_ARR=()
split_gate_rules() {
    local normalized old_ifs item
    normalized="$(printf '%s' "$1" | tr ',\t\r\n' '    ')"
    old_ifs="$IFS"
    GATE_RULES_ARR=()
    set -f
    IFS=' '
    for item in $normalized; do
        [ -n "$item" ] && GATE_RULES_ARR+=("$item")
    done
    IFS="$old_ifs"
    set +f
}

extra_args_has_flag() {
    local flag="$1" arg
    for arg in ${EXTRA_ARGS_ARR[@]+"${EXTRA_ARGS_ARR[@]}"}; do
        case "$arg" in
            "$flag"|"$flag"=*) return 0 ;;
        esac
    done
    return 1
}

detect_python() {
    local candidate
    for candidate in python3 python; do
        if command -v "$candidate" >/dev/null 2>&1 && "$candidate" -c 'import json, sys' >/dev/null 2>&1; then
            printf '%s' "$candidate"
            return 0
        fi
    done
    return 1
}

# shellcheck source=action/binary.sh
. "${ACTION_SCRIPT_DIR}/action/binary.sh"

# ---------- 1. Read & validate inputs ----------

action_mode="$(to_lower "$(trim "${INPUT_MODE:-check}")")"
[ -n "$action_mode" ] || action_mode="check"
case "$action_mode" in
    check|analyze) ;;
    *) die "Unsupported mode '$action_mode' (expected 'check' or 'analyze')" ;;
esac

version="$(trim "${INPUT_VERSION:-v0.4.0}")"
[ -n "$version" ] || version="v0.4.0"

target_path="${INPUT_PATH:-.}"
[ -n "$target_path" ] || target_path="."
config_path="$(trim "${INPUT_CONFIG:-}")"
diff_range="$(trim "${INPUT_DIFF:-}")"

analysis_raw="$(to_lower "$(trim "${INPUT_ANALYSIS:-$ANALYSIS_CODEBASE}")")"
[ -n "$analysis_raw" ] || analysis_raw="$ANALYSIS_CODEBASE"
case "$analysis_raw" in
    "$ANALYSIS_CODEBASE"|"$ANALYSIS_DATAFLOW"|both) ;;
    *) die "Unsupported analysis '$analysis_raw' (expected 'codebase', 'dataflow', or 'both')" ;;
esac

baseline_path="$(trim "${INPUT_BASELINE:-}")"
gate_mode="$(to_lower "$(trim "${INPUT_GATE:-}")")"
if [ -n "$gate_mode" ]; then
    case "$gate_mode" in
        new|all) ;;
        *) die "Unsupported gate '$gate_mode' (expected 'new' or 'all')" ;;
    esac
fi

split_gate_rules "${INPUT_GATE_RULES:-}"
advisory="$(parse_bool "advisory" "${INPUT_ADVISORY:-}")"
allow_config_changes="$(parse_bool "allow-config-changes" "${INPUT_ALLOW_CONFIG_CHANGES:-}")"
step_summary_enabled="$(parse_bool "step-summary" "${INPUT_STEP_SUMMARY:-true}")"

sarif_file="$(trim "${INPUT_SARIF_FILE:-}")"
html_file="$(trim "${INPUT_HTML_FILE:-}")"
json_file="$(trim "${INPUT_JSON_FILE:-}")"
extra_args_raw="${INPUT_EXTRA_ARGS:-}"
binary_input="$(trim "${INPUT_BINARY_PATH:-}")"

repository="$(trim "${INPUT_REPOSITORY:-LyleMi/Reforge}")"
[ -n "$repository" ] || repository="LyleMi/Reforge"
if ! printf '%s' "$repository" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$'; then
    die "Invalid repository slug '$repository' (expected 'owner/repo')"
fi

release_base_url="$(trim "${INPUT_RELEASE_BASE_URL:-}")"
release_base_url="${release_base_url%/}"
[ -z "$extra_args_raw" ] || split_extra_args "$extra_args_raw"

validate_mode_inputs() {
    if is_check_mode; then
        [ -z "$gate_mode" ] && [ "${#GATE_RULES_ARR[@]}" -eq 0 ] || die "'gate' and 'gate-rules' are only supported when mode is 'analyze'"
        [ -z "$sarif_file" ] && [ -z "$html_file" ] || die "'sarif-file' and 'html-file' are only supported when mode is 'analyze'"
        return
    fi
    [ "${#GATE_RULES_ARR[@]}" -eq 0 ] || [ -n "$gate_mode" ] || die "'gate-rules' requires 'gate' ('new' or 'all')"
    [ "$gate_mode" != "new" ] || [ -n "$baseline_path" ] || die "'gate: new' requires 'baseline'"
    ! is_enabled "$allow_config_changes" || warn "'allow-config-changes' only applies in 'check' mode and is ignored in 'analyze' mode"
    [ -z "$diff_range" ] || warn "'diff' only applies in 'check' mode and is ignored in 'analyze' mode"
}
validate_mode_inputs

# ---------- 2. Prepare temp dirs & resolve binary ----------

base_tmp="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
mkdir -p "$base_tmp"
work_tmp="$(mktemp -d "${base_tmp%/}/reforge-action-work.XXXXXX")"
trap 'rm -rf "$work_tmp"' EXIT HUP INT TERM

if [ -z "$json_file" ]; then
    out_tmp_dir="$(mktemp -d "${base_tmp%/}/reforge-action-out.XXXXXX")"
    json_file="${out_tmp_dir}/reforge-${action_mode}.json"
fi

reforge_bin=""
resolve_binary

# ---------- 3. Resolve check diff strategy ----------

resolved_diff=""
resolved_staged=0

resolve_pr_base_sha() {
    local sha py_cmd
    sha="$(trim "${REFORGE_PR_BASE_SHA:-}")"
    if [ -n "$sha" ]; then
        printf '%s' "$sha"
        return 0
    fi
    [ -n "${GITHUB_EVENT_PATH:-}" ] && [ -f "$GITHUB_EVENT_PATH" ] || return 0
    if py_cmd="$(detect_python)"; then
        "$py_cmd" -c 'import json,os; d=json.load(open(os.environ["GITHUB_EVENT_PATH"],encoding="utf-8")); print((((d.get("pull_request") or {}).get("base") or {}).get("sha") or "").strip(), end="")' 2>/dev/null || true
    elif command -v jq >/dev/null 2>&1; then
        jq -r '.pull_request.base.sha // empty' "$GITHUB_EVENT_PATH" 2>/dev/null || true
    fi
}

resolve_pr_diff_range() {
    local git_dir="$1" pr_base="$2"
    if ! git -C "$git_dir" cat-file -e "${pr_base}^{commit}" 2>/dev/null; then
        warn "PR base commit ${pr_base} is unavailable in local git history (tip: use actions/checkout with fetch-depth: 0); falling back to staged/working-tree scope."
        return 1
    fi
    if git -C "$git_dir" merge-base "$pr_base" HEAD >/dev/null 2>&1; then
        resolved_diff="${pr_base}...HEAD"
        info "Auto-computed pull request diff range: ${resolved_diff}"
    else
        resolved_diff="${pr_base}..HEAD"
        info "Auto-computed pull request diff range (no merge-base): ${resolved_diff}"
    fi
    return 0
}

resolve_check_diff_strategy() {
    if [ -n "$diff_range" ]; then
        resolved_diff="$diff_range"
        return 0
    fi
    if extra_args_has_flag "--diff" || extra_args_has_flag "--staged" || extra_args_has_flag "--files"; then
        return 0
    fi

    local git_dir="$target_path"
    [ -f "$git_dir" ] && git_dir="$(dirname "$git_dir")"
    command -v git >/dev/null 2>&1 && [ -d "$git_dir" ] || return 0
    git -C "$git_dir" "$GIT_REV_PARSE" --show-toplevel >/dev/null 2>&1 || return 0

    local pr_base=""
    case "${GITHUB_EVENT_NAME:-}" in
        pull_request|pull_request_target) pr_base="$(resolve_pr_base_sha)" ;;
        *) pr_base="$(trim "${REFORGE_PR_BASE_SHA:-}")" ;;
    esac

    if [ -n "$pr_base" ] && [ "$pr_base" != "0000000000000000000000000000000000000000" ]; then
        resolve_pr_diff_range "$git_dir" "$pr_base" && return 0
    fi

    if ! git -C "$git_dir" "$GIT_REV_PARSE" --verify -q HEAD >/dev/null 2>&1; then
        if ! git -C "$git_dir" diff --cached --quiet 2>/dev/null; then
            resolved_staged=1
            info "No HEAD commit found; falling back to --staged scope."
        fi
    fi
}

# ---------- 4. Execute reforge ----------

mkdir -p "$(dirname "$json_file")"
raw_exit_code=0
emitted_sarif=""
emitted_html=""

append_analysis_flags() {
    case "$analysis_raw" in
        "$ANALYSIS_CODEBASE") cmd_args+=("$FLAG_ANALYSIS" "$ANALYSIS_CODEBASE") ;;
        "$ANALYSIS_DATAFLOW") cmd_args+=("$FLAG_ANALYSIS" "$ANALYSIS_DATAFLOW") ;;
        both) cmd_args+=("$FLAG_ANALYSIS" "$ANALYSIS_CODEBASE" "$FLAG_ANALYSIS" "$ANALYSIS_DATAFLOW") ;;
    esac
}

run_check_mode() {
    resolve_check_diff_strategy
    cmd_args=("$reforge_bin" "check" "$target_path")
    extra_args_has_flag "$FLAG_REPRODUCIBLE" || cmd_args+=("$FLAG_REPRODUCIBLE")
    [ -z "$config_path" ] || cmd_args+=("--config" "$config_path")
    if [ -n "$resolved_diff" ]; then
        cmd_args+=("--diff" "$resolved_diff")
    elif is_enabled "$resolved_staged"; then
        cmd_args+=("--staged")
    fi
    [ "$analysis_raw" = "$ANALYSIS_CODEBASE" ] || append_analysis_flags
    [ -z "$baseline_path" ] || cmd_args+=("--baseline" "$baseline_path")
    ! is_enabled "$allow_config_changes" || cmd_args+=("--allow-config-changes")
    cmd_args+=("--output" "json" "--output-file" "$json_file")
    for extra in ${EXTRA_ARGS_ARR[@]+"${EXTRA_ARGS_ARR[@]}"}; do cmd_args+=("$extra"); done

    info "Running: reforge check ${target_path}"
    set +e
    "${cmd_args[@]}"
    raw_exit_code=$?
    set -e
}

run_analyze_mode() {
    cmd_args=("$reforge_bin" "analyze" "$target_path")
    extra_args_has_flag "$FLAG_REPRODUCIBLE" || cmd_args+=("$FLAG_REPRODUCIBLE")
    [ -z "$config_path" ] || cmd_args+=("--config" "$config_path")
    append_analysis_flags
    [ -z "$baseline_path" ] || cmd_args+=("--baseline" "$baseline_path")
    for extra in ${EXTRA_ARGS_ARR[@]+"${EXTRA_ARGS_ARR[@]}"}; do cmd_args+=("$extra"); done

    local json_cmd=("${cmd_args[@]}" "--output" "json" "--output-file" "$json_file")
    [ -z "$gate_mode" ] || json_cmd+=("--gate" "$gate_mode")
    for rule_id in ${GATE_RULES_ARR[@]+"${GATE_RULES_ARR[@]}"}; do json_cmd+=("--gate-rule" "$rule_id"); done

    info "Running: reforge analyze ${target_path} (analysis=${analysis_raw})"
    set +e
    "${json_cmd[@]}"
    raw_exit_code=$?
    set -e

    [ -s "$json_file" ] || return 0
    if [ -n "$sarif_file" ]; then
        mkdir -p "$(dirname "$sarif_file")"
        info "Writing SARIF report to ${sarif_file}"
        "${cmd_args[@]}" --output sarif --output-file "$sarif_file" || die "Failed to generate SARIF report at ${sarif_file}"
        emitted_sarif="$sarif_file"
    fi
    if [ -n "$html_file" ]; then
        mkdir -p "$(dirname "$html_file")"
        info "Writing HTML report to ${html_file}"
        "${cmd_args[@]}" --output html --output-file "$html_file" || die "Failed to generate HTML report at ${html_file}"
        emitted_html="$html_file"
    fi
}

if is_check_mode; then
    run_check_mode
else
    run_analyze_mode
fi

# ---------- 5. Parse report & write step summary ----------

valid_report=0
findings_count="0"
summary_md_file="${work_tmp}/step-summary.md"
meta_file="${work_tmp}/report-meta.txt"

render_summary_with_jq() {
    local jq_expr heading label parsed_count
    if is_check_mode; then
        jq_expr='.finding_count | tostring'
        heading='## Reforge (`check`)'
        label='Findings'
    else
        jq_expr='.summary.issue_count | tostring'
        heading='## Reforge (`analyze`)'
        label='Findings (Issues)'
    fi
    if parsed_count="$(jq -er "$jq_expr" "$json_file" 2>/dev/null)"; then
        valid_report=1
        findings_count="$parsed_count"
        {
            printf '%s\n\n' "$heading"
            printf -- '- **Exit code:** `%s`\n' "$raw_exit_code"
            printf -- '- **%s:** `%s`\n\n' "$label" "$findings_count"
        } > "$summary_md_file"
    fi
}

advisory_label="false"
is_enabled "$advisory" && advisory_label="true"

if [ -s "$json_file" ]; then
    if py_cmd="$(detect_python)"; then
        if REFORGE_SUMMARY_JSON="$json_file" \
            REFORGE_SUMMARY_MODE="$action_mode" \
            REFORGE_SUMMARY_EXIT_CODE="$raw_exit_code" \
            REFORGE_SUMMARY_ADVISORY="$advisory_label" \
            REFORGE_SUMMARY_ANALYSIS="$analysis_raw" \
            REFORGE_SUMMARY_MD_OUT="$summary_md_file" \
            REFORGE_SUMMARY_META_OUT="$meta_file" \
            REFORGE_SUMMARY_SARIF="$emitted_sarif" \
            REFORGE_SUMMARY_HTML="$emitted_html" \
            "$py_cmd" "${ACTION_SCRIPT_DIR}/action/summary.py"; then
            valid_report=1
            findings_count="$(cat "$meta_file")"
        fi
    elif command -v jq >/dev/null 2>&1; then
        render_summary_with_jq
    fi
fi

if is_enabled "$step_summary_enabled" && [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    mkdir -p "$(dirname "$GITHUB_STEP_SUMMARY")"
    if [ -s "$summary_md_file" ]; then
        cat "$summary_md_file" >> "$GITHUB_STEP_SUMMARY"
    else
        {
            printf '## Reforge (`%s`)\n\n' "$action_mode"
            printf -- '- **Status:** `ERROR`\n'
            printf -- '- **Exit code:** `%s`\n' "$raw_exit_code"
            printf -- '- **Note:** Reforge exited before writing a valid JSON report.\n\n'
        } >> "$GITHUB_STEP_SUMMARY"
    fi
fi

# ---------- 6. Emit outputs & exit ----------

emitted_json=""
is_enabled "$valid_report" && [ -f "$json_file" ] && emitted_json="$json_file"

write_github_output "exit-code" "$raw_exit_code"
write_github_output "findings-count" "$findings_count"
write_github_output "json-file" "$emitted_json"
write_github_output "sarif-file" "$emitted_sarif"
write_github_output "html-file" "$emitted_html"
write_github_output "binary-path" "$reforge_bin"

if [ "$raw_exit_code" -ne 0 ]; then
    if is_enabled "$advisory" && is_enabled "$valid_report"; then
        info "Reforge ${action_mode} exited with code ${raw_exit_code} (${findings_count} finding(s)); continuing because advisory=true."
        exit 0
    fi
    exit "$raw_exit_code"
fi
exit 0
