#!/usr/bin/env bash
set -euo pipefail

# Reforge GitHub Action runner for Linux and macOS (bash 3.2+ compatible).
# All inputs are consumed exclusively from environment variables to prevent
# expression/shell injection.

die() {
    printf '::error::%s\n' "$*" >&2
    exit 1
}

warn() {
    printf '::warning::%s\n' "$*" >&2
}

info() {
    printf '%s\n' "$*"
}

to_lower() {
    printf '%s' "$1" | tr '[:upper:]' '[:lower:]'
}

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
        true|1|yes) printf 'true' ;;
        false|0|no|'') printf 'false' ;;
        *) die "Invalid boolean value for ${name}: '$2' (expected 'true' or 'false')" ;;
    esac
}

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
    if [ -z "${GITHUB_OUTPUT:-}" ]; then
        return 0
    fi
    # Strip CR/LF from single-line output values to avoid output-file injection.
    val="${val//$'\r'/}"
    val="${val//$'\n'/}"
    printf '%s=%s\n' "$key" "$val" >> "$GITHUB_OUTPUT"
}

# Pure-bash quote-aware argument splitter (never invokes eval or shell expansion).
EXTRA_ARGS_ARR=()
split_extra_args() {
    local input="$1"
    local len="${#input}"
    local i=0
    local state="normal" # normal | single | double
    local token=""
    local has_token=0
    local ch next

    EXTRA_ARGS_ARR=()
    while [ "$i" -lt "$len" ]; do
        ch="${input:i:1}"
        if [ "$state" = "normal" ]; then
            case "$ch" in
                ' '|$'\t'|$'\n'|$'\r')
                    if [ "$has_token" -eq 1 ]; then
                        EXTRA_ARGS_ARR+=("$token")
                        token=""
                        has_token=0
                    fi
                    ;;
                "'")
                    state="single"
                    has_token=1
                    ;;
                '"')
                    state="double"
                    has_token=1
                    ;;
                '\')
                    if [ $((i + 1)) -lt "$len" ]; then
                        i=$((i + 1))
                        token+="${input:i:1}"
                    else
                        token+='\'
                    fi
                    has_token=1
                    ;;
                *)
                    token+="$ch"
                    has_token=1
                    ;;
            esac
        elif [ "$state" = "single" ]; then
            if [ "$ch" = "'" ]; then
                state="normal"
            else
                token+="$ch"
            fi
        else
            if [ "$ch" = '"' ]; then
                state="normal"
            elif [ "$ch" = '\' ] && [ $((i + 1)) -lt "$len" ]; then
                next="${input:i+1:1}"
                case "$next" in
                    '"'|'\'|'$'|'`')
                        i=$((i + 1))
                        token+="$next"
                        ;;
                    *)
                        token+='\'
                        ;;
                esac
            else
                token+="$ch"
            fi
        fi
        i=$((i + 1))
    done

    if [ "$state" != "normal" ]; then
        die "Unterminated quote in extra-args"
    fi
    if [ "$has_token" -eq 1 ]; then
        EXTRA_ARGS_ARR+=("$token")
    fi
}

GATE_RULES_ARR=()
split_gate_rules() {
    local raw="$1"
    local normalized
    normalized="$(printf '%s' "$raw" | tr ',\t\r\n' '    ')"
    local old_ifs="$IFS"
    local item
    GATE_RULES_ARR=()
    set -f
    IFS=' '
    for item in $normalized; do
        if [ -n "$item" ]; then
            GATE_RULES_ARR+=("$item")
        fi
    done
    IFS="$old_ifs"
    set +f
}

extra_args_has_flag() {
    local flag="$1"
    local arg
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
        if command -v "$candidate" >/dev/null 2>&1; then
            if "$candidate" -c 'import json, sys' >/dev/null 2>&1; then
                printf '%s' "$candidate"
                return 0
            fi
        fi
    done
    return 1
}

# ---------- 1. Read & validate inputs ----------

mode="$(to_lower "$(trim "${INPUT_MODE:-check}")")"
[ -n "$mode" ] || mode="check"
case "$mode" in
    check|analyze) ;;
    *) die "Unsupported mode '$mode' (expected 'check' or 'analyze')" ;;
esac

version="$(trim "${INPUT_VERSION:-v0.4.0}")"
[ -n "$version" ] || version="v0.4.0"

target_path="${INPUT_PATH:-.}"
[ -n "$target_path" ] || target_path="."

config_path="$(trim "${INPUT_CONFIG:-}")"
diff_range="$(trim "${INPUT_DIFF:-}")"

analysis_raw="$(to_lower "$(trim "${INPUT_ANALYSIS:-codebase}")")"
[ -n "$analysis_raw" ] || analysis_raw="codebase"
case "$analysis_raw" in
    codebase|dataflow|both) ;;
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

gate_rules_raw="${INPUT_GATE_RULES:-}"
split_gate_rules "$gate_rules_raw"

advisory="$(parse_bool "advisory" "${INPUT_ADVISORY:-false}")"
allow_config_changes="$(parse_bool "allow-config-changes" "${INPUT_ALLOW_CONFIG_CHANGES:-false}")"
step_summary_enabled="$(parse_bool "step-summary" "${INPUT_STEP_SUMMARY:-true}")"

sarif_file="$(trim "${INPUT_SARIF_FILE:-}")"
html_file="$(trim "${INPUT_HTML_FILE:-}")"
json_file="$(trim "${INPUT_JSON_FILE:-}")"
extra_args_raw="${INPUT_EXTRA_ARGS:-}"
binary_input="$(trim "${INPUT_BINARY_PATH:-}")"

repository="$(trim "${INPUT_REPOSITORY:-LyleMi/Reforge}")"
[ -n "$repository" ] || repository="LyleMi/Reforge"
case "$repository" in
    */*)
        if ! printf '%s' "$repository" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$'; then
            die "Invalid repository slug '$repository' (expected 'owner/repo')"
        fi
        ;;
    *) die "Invalid repository slug '$repository' (expected 'owner/repo')" ;;
esac

release_base_url="$(trim "${INPUT_RELEASE_BASE_URL:-}")"
release_base_url="${release_base_url%/}"

if [ -n "$extra_args_raw" ]; then
    split_extra_args "$extra_args_raw"
fi

# Mode-specific input validation (fail closed on unsupported gating inputs)
if [ "$mode" = "check" ]; then
    if [ -n "$gate_mode" ] || [ "${#GATE_RULES_ARR[@]}" -gt 0 ]; then
        die "'gate' and 'gate-rules' are only supported when mode is 'analyze'"
    fi
    if [ -n "$sarif_file" ] || [ -n "$html_file" ]; then
        die "'sarif-file' and 'html-file' are only supported when mode is 'analyze'"
    fi
else
    if [ "${#GATE_RULES_ARR[@]}" -gt 0 ] && [ -z "$gate_mode" ]; then
        die "'gate-rules' requires 'gate' ('new' or 'all')"
    fi
    if [ "$gate_mode" = "new" ] && [ -z "$baseline_path" ]; then
        die "'gate: new' requires 'baseline'"
    fi
    if [ "$allow_config_changes" = "true" ]; then
        warn "'allow-config-changes' only applies in 'check' mode and is ignored in 'analyze' mode"
    fi
    if [ -n "$diff_range" ]; then
        warn "'diff' only applies in 'check' mode and is ignored in 'analyze' mode"
    fi
fi

# ---------- 2. Prepare temp dirs & default JSON path ----------

base_tmp="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
mkdir -p "$base_tmp"

work_tmp="$(mktemp -d "${base_tmp%/}/reforge-action-work.XXXXXX")"
cleanup() {
    rm -rf "$work_tmp"
}
trap cleanup EXIT HUP INT TERM

if [ -z "$json_file" ]; then
    out_tmp_dir="$(mktemp -d "${base_tmp%/}/reforge-action-out.XXXXXX")"
    json_file="${out_tmp_dir}/reforge-${mode}.json"
fi

# ---------- 3. Resolve or download & verify reforge binary ----------

reforge_bin=""
resolve_binary() {
    if [ -n "$binary_input" ]; then
        [ -f "$binary_input" ] || die "binary-path does not exist: $binary_input"
        [ -x "$binary_input" ] || die "binary-path is not executable: $binary_input"
        local actual_ver
        actual_ver="$("$binary_input" --version 2>&1)" || die "Failed to run '$binary_input --version': $actual_ver"
        case "$actual_ver" in
            reforge\ *) ;;
            *) die "binary-path '$binary_input' reported unexpected version: '$actual_ver'" ;;
        esac
        info "Using local reforge binary: $binary_input ($actual_ver)"
        reforge_bin="$(resolve_abs_path "$binary_input")"
        return 0
    fi

    command -v curl >/dev/null 2>&1 || die "curl is required to download reforge release archives"
    command -v tar >/dev/null 2>&1 || die "tar is required to unpack reforge release archives"

    local tag="$version"
    local tag_lower
    tag_lower="$(to_lower "$tag")"
    if [ "$tag_lower" = "latest" ]; then
        if [ -n "${REFORGE_LATEST_VERSION:-}" ]; then
            tag="$(trim "$REFORGE_LATEST_VERSION")"
        else
            local latest_url
            latest_url="$(curl -fsSL -o /dev/null -w '%{url_effective}' "https://github.com/${repository}/releases/latest")" \
                || die "Failed to resolve latest release tag for ${repository}"
            tag="${latest_url##*/}"
        fi
    fi

    if ! printf '%s' "$tag" | grep -Eq '^v[0-9][0-9A-Za-z._-]*$'; then
        die "Invalid release tag '$tag' (expected format like 'v0.4.0')"
    fi

    local os_name arch_name platform architecture
    os_name="$(uname -s)"
    arch_name="$(uname -m)"
    case "$os_name" in
        Linux) platform="linux" ;;
        Darwin) platform="macos" ;;
        *) die "Unsupported operating system for action-run.sh: $os_name" ;;
    esac
    case "$arch_name" in
        x86_64|amd64) architecture="x86_64" ;;
        arm64|aarch64) architecture="aarch64" ;;
        *) die "Unsupported CPU architecture: $arch_name" ;;
    esac
    if [ "$platform" = "linux" ] && [ "$architecture" != "x86_64" ]; then
        die "Linux releases currently support x86_64 only (detected: $arch_name)"
    fi

    local asset="reforge-${platform}-${architecture}.tar.gz"
    local download_base="$release_base_url"
    if [ -z "$download_base" ]; then
        download_base="https://github.com/${repository}/releases/download"
    fi

    local archive_path="${work_tmp}/${asset}"
    local sums_path="${work_tmp}/SHA256SUMS"
    info "Downloading ${asset} (${tag}) from ${download_base}/${tag}..."
    curl -fsSL "${download_base}/${tag}/${asset}" -o "$archive_path" \
        || die "Failed to download ${download_base}/${tag}/${asset}"
    curl -fsSL "${download_base}/${tag}/SHA256SUMS" -o "$sums_path" \
        || die "Failed to download ${download_base}/${tag}/SHA256SUMS"

    local expected actual
    expected="$(awk -v name="$asset" '$2 == name || $2 == "*" name { print $1; exit }' "$sums_path" | tr '[:upper:]' '[:lower:]')"
    if ! printf '%s' "$expected" | grep -Eq '^[0-9a-f]{64}$'; then
        die "Valid SHA-256 checksum entry missing for ${asset} in SHA256SUMS"
    fi

    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$archive_path" | awk '{print $1}' | tr '[:upper:]' '[:lower:]')"
    elif command -v shasum >/dev/null 2>&1; then
        actual="$(shasum -a 256 "$archive_path" | awk '{print $1}' | tr '[:upper:]' '[:lower:]')"
    else
        die "sha256sum or shasum is required to verify release checksums"
    fi

    if [ "$actual" != "$expected" ]; then
        die "SHA-256 verification failed for ${asset}: expected ${expected}, got ${actual}"
    fi
    info "Verified SHA-256 checksum for ${asset}"

    local unpacked="${work_tmp}/unpacked"
    mkdir -p "$unpacked"
    tar -xzf "$archive_path" -C "$unpacked" || die "Failed to extract ${asset}"

    local extracted_bin="${unpacked}/reforge"
    if [ ! -f "$extracted_bin" ] || [ -L "$extracted_bin" ]; then
        die "Release archive ${asset} does not contain a regular 'reforge' binary"
    fi
    chmod +x "$extracted_bin"

    local expected_version="${tag#v}"
    local actual_version
    actual_version="$("$extracted_bin" --version 2>&1)" || die "Failed to execute downloaded binary: $actual_version"
    if [ "$actual_version" != "reforge ${expected_version}" ]; then
        die "Downloaded binary reports '${actual_version}', expected 'reforge ${expected_version}'"
    fi

    local install_dir
    install_dir="$(mktemp -d "${base_tmp%/}/reforge-action-bin.XXXXXX")"
    cp "$extracted_bin" "${install_dir}/reforge"
    chmod +x "${install_dir}/reforge"
    info "Verified ${actual_version} at ${install_dir}/reforge"
    reforge_bin="${install_dir}/reforge"
}

resolve_binary

# ---------- 4. Resolve check diff strategy ----------

resolved_diff=""
resolved_staged="false"

resolve_pr_base_sha() {
    local sha
    sha="$(trim "${REFORGE_PR_BASE_SHA:-}")"
    if [ -n "$sha" ]; then
        printf '%s' "$sha"
        return 0
    fi
    if [ -n "${GITHUB_EVENT_PATH:-}" ] && [ -f "$GITHUB_EVENT_PATH" ]; then
        local py_cmd
        if py_cmd="$(detect_python)"; then
            "$py_cmd" - <<'PY' 2>/dev/null || true
import json, os
path = os.environ.get("GITHUB_EVENT_PATH", "")
try:
    with open(path, "r", encoding="utf-8") as fh:
        data = json.load(fh)
    sha = ((data.get("pull_request") or {}).get("base") or {}).get("sha") or ""
    if isinstance(sha, str):
        print(sha.strip(), end="")
except Exception:
    pass
PY
        elif command -v jq >/dev/null 2>&1; then
            jq -r '.pull_request.base.sha // empty' "$GITHUB_EVENT_PATH" 2>/dev/null || true
        fi
    fi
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
    if [ -f "$git_dir" ]; then
        git_dir="$(dirname "$git_dir")"
    fi
    if ! command -v git >/dev/null 2>&1 || [ ! -d "$git_dir" ]; then
        return 0
    fi
    if ! git -C "$git_dir" rev-parse --show-toplevel >/dev/null 2>&1; then
        return 0
    fi

    local event_name="${GITHUB_EVENT_NAME:-}"
    local pr_base=""
    case "$event_name" in
        pull_request|pull_request_target)
            pr_base="$(resolve_pr_base_sha)"
            ;;
        *)
            if [ -n "${REFORGE_PR_BASE_SHA:-}" ]; then
                pr_base="$(trim "$REFORGE_PR_BASE_SHA")"
            fi
            ;;
    esac

    if [ -n "$pr_base" ] && [ "$pr_base" != "0000000000000000000000000000000000000000" ]; then
        if git -C "$git_dir" cat-file -e "${pr_base}^{commit}" 2>/dev/null; then
            if git -C "$git_dir" merge-base "$pr_base" HEAD >/dev/null 2>&1; then
                resolved_diff="${pr_base}...HEAD"
                info "Auto-computed pull request diff range: ${resolved_diff}"
                return 0
            else
                resolved_diff="${pr_base}..HEAD"
                info "Auto-computed pull request diff range (no merge-base): ${resolved_diff}"
                return 0
            fi
        else
            warn "PR base commit ${pr_base} is unavailable in local git history (tip: use actions/checkout with fetch-depth: 0); falling back to staged/working-tree scope."
        fi
    fi

    # Graceful fallback: if HEAD does not exist yet and staged changes are present, use --staged;
    # otherwise rely on reforge check's default working-tree scope (includes staged, unstaged, and untracked files).
    if ! git -C "$git_dir" rev-parse --verify -q HEAD >/dev/null 2>&1; then
        if ! git -C "$git_dir" diff --cached --quiet 2>/dev/null; then
            resolved_staged="true"
            info "No HEAD commit found; falling back to --staged scope."
        fi
    fi
}

# ---------- 5. Execute reforge ----------

mkdir -p "$(dirname "$json_file")"

raw_exit_code=0
emitted_sarif=""
emitted_html=""

if [ "$mode" = "check" ]; then
    resolve_check_diff_strategy

    cmd=("$reforge_bin" "check" "$target_path")
    if ! extra_args_has_flag "--reproducible"; then
        cmd+=("--reproducible")
    fi
    if [ -n "$config_path" ]; then
        cmd+=("--config" "$config_path")
    fi
    if [ -n "$resolved_diff" ]; then
        cmd+=("--diff" "$resolved_diff")
    elif [ "$resolved_staged" = "true" ]; then
        cmd+=("--staged")
    fi
    if [ "$analysis_raw" = "dataflow" ]; then
        cmd+=("--analysis" "dataflow")
    elif [ "$analysis_raw" = "both" ]; then
        cmd+=("--analysis" "codebase" "--analysis" "dataflow")
    fi
    if [ -n "$baseline_path" ]; then
        cmd+=("--baseline" "$baseline_path")
    fi
    if [ "$allow_config_changes" = "true" ]; then
        cmd+=("--allow-config-changes")
    fi
    cmd+=("--output" "json" "--output-file" "$json_file")
    for extra in ${EXTRA_ARGS_ARR[@]+"${EXTRA_ARGS_ARR[@]}"}; do
        cmd+=("$extra")
    done

    info "Running: reforge check ${target_path}"
    set +e
    "${cmd[@]}"
    raw_exit_code=$?
    set -e
else
    base_cmd=("$reforge_bin" "analyze" "$target_path")
    if ! extra_args_has_flag "--reproducible"; then
        base_cmd+=("--reproducible")
    fi
    if [ -n "$config_path" ]; then
        base_cmd+=("--config" "$config_path")
    fi
    case "$analysis_raw" in
        codebase) base_cmd+=("--analysis" "codebase") ;;
        dataflow) base_cmd+=("--analysis" "dataflow") ;;
        both) base_cmd+=("--analysis" "codebase" "--analysis" "dataflow") ;;
    esac
    if [ -n "$baseline_path" ]; then
        base_cmd+=("--baseline" "$baseline_path")
    fi
    for extra in ${EXTRA_ARGS_ARR[@]+"${EXTRA_ARGS_ARR[@]}"}; do
        base_cmd+=("$extra")
    done

    json_cmd=("${base_cmd[@]}" "--output" "json" "--output-file" "$json_file")
    if [ -n "$gate_mode" ]; then
        json_cmd+=("--gate" "$gate_mode")
    fi
    for rule_id in ${GATE_RULES_ARR[@]+"${GATE_RULES_ARR[@]}"}; do
        json_cmd+=("--gate-rule" "$rule_id")
    done

    info "Running: reforge analyze ${target_path} (analysis=${analysis_raw})"
    set +e
    "${json_cmd[@]}"
    raw_exit_code=$?
    set -e

    # Generate optional SARIF and HTML outputs whenever analysis succeeded enough to write JSON.
    if [ -s "$json_file" ]; then
        if [ -n "$sarif_file" ]; then
            mkdir -p "$(dirname "$sarif_file")"
            info "Writing SARIF report to ${sarif_file}"
            "${base_cmd[@]}" --output sarif --output-file "$sarif_file" \
                || die "Failed to generate SARIF report at ${sarif_file}"
            emitted_sarif="$sarif_file"
        fi
        if [ -n "$html_file" ]; then
            mkdir -p "$(dirname "$html_file")"
            info "Writing HTML report to ${html_file}"
            "${base_cmd[@]}" --output html --output-file "$html_file" \
                || die "Failed to generate HTML report at ${html_file}"
            emitted_html="$html_file"
        fi
    fi
fi

# ---------- 6. Parse report, print log summary, & write step summary ----------

valid_report="false"
findings_count="0"
summary_md_file="${work_tmp}/step-summary.md"
meta_file="${work_tmp}/report-meta.txt"

if [ -s "$json_file" ]; then
    if py_cmd="$(detect_python)"; then
        export REFORGE_SUMMARY_JSON="$json_file"
        export REFORGE_SUMMARY_MODE="$mode"
        export REFORGE_SUMMARY_EXIT_CODE="$raw_exit_code"
        export REFORGE_SUMMARY_ADVISORY="$advisory"
        export REFORGE_SUMMARY_ANALYSIS="$analysis_raw"
        export REFORGE_SUMMARY_MD_OUT="$summary_md_file"
        export REFORGE_SUMMARY_META_OUT="$meta_file"
        export REFORGE_SUMMARY_SARIF="$emitted_sarif"
        export REFORGE_SUMMARY_HTML="$emitted_html"
        if "$py_cmd" - <<'PY'
import json
import os
import sys

json_path = os.environ["REFORGE_SUMMARY_JSON"]
mode = os.environ["REFORGE_SUMMARY_MODE"]
exit_code = int(os.environ["REFORGE_SUMMARY_EXIT_CODE"])
advisory = os.environ["REFORGE_SUMMARY_ADVISORY"] == "true"
analysis_req = os.environ["REFORGE_SUMMARY_ANALYSIS"]
md_out = os.environ["REFORGE_SUMMARY_MD_OUT"]
meta_out = os.environ["REFORGE_SUMMARY_META_OUT"]
sarif_file = os.environ.get("REFORGE_SUMMARY_SARIF", "")
html_file = os.environ.get("REFORGE_SUMMARY_HTML", "")

with open(json_path, "r", encoding="utf-8") as fh:
    data = json.load(fh)

def md_cell(text):
    text = str(text if text is not None else "")
    text = text.replace("\r\n", " ").replace("\n", " ").replace("\r", " ")
    text = text.replace("|", "\\|").replace("`", "'")
    if len(text) > 180:
        text = text[:177] + "..."
    return text

def fmt_location(loc):
    path = loc.get("path") or ""
    line = loc.get("line")
    if line is not None:
        return f"{path}:{line}"
    return path

def issue_location(issue):
    for ev in issue.get("evidence") or []:
        locs = ev.get("locations") or []
        if locs:
            return fmt_location(locs[0])
        witness = ev.get("witness")
        if isinstance(witness, dict):
            src = witness.get("source") or {}
            if src.get("path"):
                return fmt_location(src)
    subj = issue.get("subject") or {}
    if isinstance(subj, dict):
        entity = subj.get("entity")
        if isinstance(entity, dict) and entity.get("path"):
            return entity["path"]
        members = subj.get("members")
        if isinstance(members, list) and members:
            first = members[0]
            if isinstance(first, dict) and first.get("path"):
                if len(members) > 1:
                    return f"{first['path']} (+{len(members) - 1})"
                return first["path"]
        kind = subj.get("kind")
        if kind:
            return kind
    return "-"

status_label = "PASS" if exit_code == 0 else ("FAIL (advisory)" if advisory else "FAIL")
lines = []
findings_count = 0

if mode == "check":
    if not isinstance(data, dict) or "finding_count" not in data or "findings" not in data:
        sys.exit(2)
    findings = data.get("findings") or []
    findings_count = int(data.get("finding_count", len(findings)))
    scope = data.get("scope", "unknown")
    changed_files = data.get("changed_files") or []
    skipped = int(data.get("skipped_preexisting", 0))
    unknown_baseline = data.get("unknown_baseline") or []

    print(
        f"Reforge check summary: status={data.get('status', 'unknown')} "
        f"scope={scope} changed_files={len(changed_files)} "
        f"findings={findings_count} skipped_preexisting={skipped}"
    )
    for idx, f in enumerate(findings[:10], start=1):
        locs = f.get("changed_locations") or []
        loc_str = fmt_location(locs[0]) if locs else "-"
        print(f"  {idx}. [{f.get('rule', '-')}] {loc_str} - {f.get('message') or f.get('title', '')}")

    lines.append("## Reforge (`check`)")
    lines.append("")
    lines.append(f"- **Status:** `{status_label}` (report status: `{data.get('status', 'unknown')}`)")
    lines.append(f"- **Exit code:** `{exit_code}`")
    lines.append(
        f"- **Scope:** `{md_cell(scope)}` ({len(changed_files)} changed file(s), "
        f"{skipped} preexisting skipped)"
    )
    lines.append(f"- **Findings:** `{findings_count}`")
    if unknown_baseline:
        lines.append(f"- **Unknown baseline states:** `{len(unknown_baseline)}` (fail-closed)")
    lines.append("")

    if findings:
        lines.append("### Top findings")
        lines.append("")
        lines.append("| Rule | Location | Message |")
        lines.append("| --- | --- | --- |")
        limit = 20
        for f in findings[:limit]:
            locs = f.get("changed_locations") or []
            loc_str = fmt_location(locs[0]) if locs else "-"
            msg = f.get("message") or f.get("title") or ""
            lines.append(
                f"| `{md_cell(f.get('rule', '-'))}` | `{md_cell(loc_str)}` | {md_cell(msg)} |"
            )
        if len(findings) > limit:
            lines.append("")
            lines.append(f"_Showing top {limit} of {len(findings)} findings._")
        lines.append("")

    if unknown_baseline:
        lines.append("### Unknown baseline states")
        lines.append("")
        for entry in unknown_baseline[:10]:
            lines.append(
                f"- `{md_cell(entry.get('issue_id', '-'))}`: {md_cell(entry.get('reason', ''))}"
            )
        lines.append("")

    lines.append("### Coverage receipt")
    lines.append("")
    lines.append(
        "Diff-scoped `reforge check` evaluates repository rules over changed files plus "
        "anti-gaming guards (`config_tampering`, `test_weakening`, `coverage_regression`). "
        "Run with `mode: analyze` for full workspace language and rule coverage receipts."
    )
    lines.append("")
else:
    if not isinstance(data, dict) or "schema_version" not in data or "issues" not in data:
        sys.exit(2)
    issues = data.get("issues") or []
    summary = data.get("summary") or {}
    findings_count = int(summary.get("issue_count", len(issues)))
    scanned_files = int(summary.get("scanned_files", 0))
    suppression = data.get("suppression") or {}
    supp_count = int(suppression.get("evidence_count", 0))
    coverage = data.get("coverage") or {}
    baseline_cmp = data.get("baseline_comparison")

    advisory_cnt = sum(1 for i in issues if i.get("kind") == "advisory")
    policy_cnt = sum(1 for i in issues if i.get("kind") == "policy")

    print(
        f"Reforge analyze summary: status={status_label} exit_code={exit_code} "
        f"scanned_files={scanned_files} issues={findings_count} "
        f"(advisory={advisory_cnt}, policy={policy_cnt}) suppressions={supp_count}"
    )
    for idx, issue in enumerate(issues[:10], start=1):
        ev = (issue.get("evidence") or [{}])[0]
        rule = ev.get("rule") or issue.get("family") or "-"
        loc_str = issue_location(issue)
        print(f"  {idx}. [{rule}] ({issue.get('kind', '-')}) {loc_str} - {issue.get('title', '')}")

    lines.append("## Reforge (`analyze`)")
    lines.append("")
    lines.append(f"- **Status:** `{status_label}`")
    lines.append(f"- **Exit code:** `{exit_code}`")
    lines.append(f"- **Analysis:** `{md_cell(analysis_req)}`")
    lines.append(f"- **Scanned files:** `{scanned_files}`")
    lines.append(
        f"- **Findings (Issues):** `{findings_count}` (`{advisory_cnt}` advisory, `{policy_cnt}` policy)"
    )
    lines.append(f"- **Suppressions:** `{supp_count}` evidence item(s)")

    if isinstance(baseline_cmp, dict):
        b_issues = baseline_cmp.get("issues") or {}
        counts = {"new": 0, "updated": 0, "unchanged": 0, "absent": 0, "unknown": 0}
        for entry in b_issues.values():
            st = (entry or {}).get("state")
            if st in counts:
                counts[st] += 1
        lines.append(
            "- **Baseline comparison:** "
            f"`{counts['new']}` new, `{counts['updated']}` updated, "
            f"`{counts['unchanged']}` unchanged, `{counts['absent']}` absent, "
            f"`{counts['unknown']}` unknown"
        )
    lines.append("")

    if coverage:
        lines.append("### Coverage receipts")
        lines.append("")
        lines.append("| Analysis | Status | Scanned files | Languages | Limitations |")
        lines.append("| --- | --- | --- | --- | --- |")
        for a_name in sorted(coverage.keys()):
            a_cov = coverage[a_name] or {}
            a_status = a_cov.get("status", "unknown")
            a_files = a_cov.get("scanned_files", 0)
            langs = a_cov.get("languages") or {}
            lang_parts = []
            for l_name in sorted(langs.keys()):
                l_cov = langs[l_name] or {}
                lang_parts.append(
                    f"`{md_cell(l_name)}` ({md_cell(l_cov.get('status', 'unknown'))}, {l_cov.get('files', 0)})"
                )
            lang_str = ", ".join(lang_parts) if lang_parts else "none"
            lim_totals = {}
            for lim in a_cov.get("limitations") or []:
                code = lim.get("code")
                if code:
                    lim_totals[code] = max(lim_totals.get(code, 0), int(lim.get("count", 0)))
            for r_cov in (a_cov.get("rules") or {}).values():
                for lim in (r_cov or {}).get("limitations") or []:
                    code = lim.get("code")
                    if code:
                        lim_totals[code] = max(lim_totals.get(code, 0), int(lim.get("count", 0)))
            for l_cov in langs.values():
                for lim in (l_cov or {}).get("limitations") or []:
                    code = lim.get("code")
                    if code:
                        lim_totals[code] = max(lim_totals.get(code, 0), int(lim.get("count", 0)))
            lim_str = (
                ", ".join(f"`{md_cell(k)}` ({v})" for k, v in sorted(lim_totals.items()))
                if lim_totals
                else "none"
            )
            lines.append(
                f"| `{md_cell(a_name)}` | `{md_cell(a_status)}` | {a_files} | {lang_str} | {lim_str} |"
            )
        lines.append("")

    if issues:
        lines.append("### Top findings")
        lines.append("")
        lines.append("| Rule | Kind | Location | Message |")
        lines.append("| --- | --- | --- | --- |")
        limit = 20
        for issue in issues[:limit]:
            ev = (issue.get("evidence") or [{}])[0]
            rule = ev.get("rule") or issue.get("family") or "-"
            loc_str = issue_location(issue)
            msg = issue.get("title") or ev.get("message") or ""
            lines.append(
                f"| `{md_cell(rule)}` | `{md_cell(issue.get('kind', '-'))}` | "
                f"`{md_cell(loc_str)}` | {md_cell(msg)} |"
            )
        if len(issues) > limit:
            lines.append("")
            lines.append(f"_Showing top {limit} of {len(issues)} findings._")
        lines.append("")

    outputs_list = [f"JSON: `{md_cell(json_path)}`"]
    if sarif_file:
        outputs_list.append(f"SARIF: `{md_cell(sarif_file)}`")
    if html_file:
        outputs_list.append(f"HTML: `{md_cell(html_file)}`")
    lines.append("### Generated reports")
    lines.append("")
    for item in outputs_list:
        lines.append(f"- {item}")
    lines.append("")

with open(md_out, "w", encoding="utf-8") as fh:
    fh.write("\n".join(lines))
with open(meta_out, "w", encoding="utf-8") as fh:
    fh.write(f"{findings_count}\n")
PY
        then
            valid_report="true"
            findings_count="$(cat "$meta_file")"
        fi
    elif command -v jq >/dev/null 2>&1; then
        if [ "$mode" = "check" ]; then
            if parsed_count="$(jq -er '.finding_count | tostring' "$json_file" 2>/dev/null)"; then
                valid_report="true"
                findings_count="$parsed_count"
                {
                    printf '## Reforge (`check`)\n\n'
                    printf -- '- **Exit code:** `%s`\n' "$raw_exit_code"
                    printf -- '- **Findings:** `%s`\n\n' "$findings_count"
                } > "$summary_md_file"
            fi
        else
            if parsed_count="$(jq -er '.summary.issue_count | tostring' "$json_file" 2>/dev/null)"; then
                valid_report="true"
                findings_count="$parsed_count"
                {
                    printf '## Reforge (`analyze`)\n\n'
                    printf -- '- **Exit code:** `%s`\n' "$raw_exit_code"
                    printf -- '- **Findings (Issues):** `%s`\n\n' "$findings_count"
                } > "$summary_md_file"
            fi
        fi
    fi
fi

if [ "$step_summary_enabled" = "true" ] && [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    mkdir -p "$(dirname "$GITHUB_STEP_SUMMARY")"
    if [ -s "$summary_md_file" ]; then
        cat "$summary_md_file" >> "$GITHUB_STEP_SUMMARY"
    else
        {
            printf '## Reforge (`%s`)\n\n' "$mode"
            printf -- '- **Status:** `ERROR`\n'
            printf -- '- **Exit code:** `%s`\n' "$raw_exit_code"
            printf -- '- **Note:** Reforge exited before writing a valid JSON report.\n\n'
        } >> "$GITHUB_STEP_SUMMARY"
    fi
fi

# ---------- 7. Emit GitHub Action outputs ----------

emitted_json=""
if [ "$valid_report" = "true" ] && [ -f "$json_file" ]; then
    emitted_json="$json_file"
fi

write_github_output "exit-code" "$raw_exit_code"
write_github_output "findings-count" "$findings_count"
write_github_output "json-file" "$emitted_json"
write_github_output "sarif-file" "$emitted_sarif"
write_github_output "html-file" "$emitted_html"
write_github_output "binary-path" "$reforge_bin"

# ---------- 8. Final exit decision (advisory vs fail-closed) ----------

if [ "$raw_exit_code" -ne 0 ]; then
    if [ "$advisory" = "true" ] && [ "$valid_report" = "true" ]; then
        info "Reforge ${mode} exited with code ${raw_exit_code} (${findings_count} finding(s)); continuing because advisory=true."
        exit 0
    fi
    exit "$raw_exit_code"
fi

exit 0
