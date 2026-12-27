#!/usr/bin/env sh
set -eu

mode=plugin
explicit_mode=0
force=0
install_cli=1
plugin_dir=""
skills_dir=""
agent=codex
project_dir=""
root_dir=""

usage() {
    cat <<'EOF'
Usage: scripts/install-agent-workflow.sh [options]

  --plugin                    Install the standard plugin bundle (default for
                              codex and agy; opt-in for claude).
  --skills-only               Install skills without the plugin manifest.
  --plugin-dir DIR            Exact plugin destination (codex, agy, or claude).
  --skills-dir DIR            Exact skills parent directory.
  --skip-cli                  Do not install the Reforge CLI.
  --install-cli               Install the Reforge CLI (default).
  --force                     Atomically replace an existing installation.
  --agent NAME                Target agent: codex, claude, agy, dsh, gemini,
                              opencode, codebuddy, cursor, generic, or all.
  --project-dir DIR           Install project-local files into DIR.
  --root-dir DIR              Override the selected agent's global root/config dir.
  -h, --help                  Print this help and exit.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --plugin) mode=plugin; explicit_mode=1; shift ;;
        --skills-only) mode=skills; explicit_mode=1; shift ;;
        --plugin-dir) plugin_dir="${2:?missing --plugin-dir value}"; shift 2 ;;
        --skills-dir) skills_dir="${2:?missing --skills-dir value}"; shift 2 ;;
        --skip-cli) install_cli=0; shift ;;
        --install-cli) install_cli=1; shift ;;
        --force) force=1; shift ;;
        --agent) agent="${2:?missing --agent value}"; shift 2 ;;
        --project-dir) project_dir="${2:?missing --project-dir value}"; shift 2 ;;
        --root-dir) root_dir="${2:?missing --root-dir value}"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
done

case "$agent" in codex|claude|agy|dsh|gemini|opencode|codebuddy|cursor|generic|all) ;; *) echo "Unsupported agent: $agent" >&2; exit 2;; esac
if [ -n "$plugin_dir" ] && [ "$mode" = skills ]; then
    echo "Cannot combine --plugin-dir with --skills-only" >&2
    exit 2
fi

script_dir=$(CDPATH= cd "$(dirname "$0")" && pwd -P)
repo_root=$(CDPATH= cd "$script_dir/.." && pwd -P)
explicit_plugin_dir="$plugin_dir"
explicit_skills_dir="$skills_dir"

cleanup_stage_source=""
cleanup_stage=""
cleanup_backup=""
cleanup_restore_target=""
cleanup_tmp_file=""
cleanup_block_file=""

cleanup_on_exit() {
    if [ -n "$cleanup_restore_target" ] && [ -n "$cleanup_backup" ] \
        && [ -e "$cleanup_backup/prev" ] && [ ! -e "$cleanup_restore_target" ]; then
        mv "$cleanup_backup/prev" "$cleanup_restore_target" 2>/dev/null || true
    fi
    [ -z "$cleanup_tmp_file" ] || rm -f "$cleanup_tmp_file"
    [ -z "$cleanup_block_file" ] || rm -f "$cleanup_block_file"
    [ -z "$cleanup_stage" ] || rm -rf "$cleanup_stage"
    [ -z "$cleanup_backup" ] || rm -rf "$cleanup_backup"
    [ -z "$cleanup_stage_source" ] || rm -rf "$cleanup_stage_source"
}
trap cleanup_on_exit EXIT HUP INT TERM

for required in \
    "$repo_root/.codex-plugin/plugin.json" \
    "$repo_root/.codex-plugin/bundle.json" \
    "$repo_root/.claude-plugin/plugin.json" \
    "$repo_root/.claude-plugin/marketplace.json" \
    "$repo_root/.antigravity-plugin/plugin.json" \
    "$repo_root/hooks.json" \
    "$repo_root/hooks/hooks.json" \
    "$repo_root/hooks/dsh-hooks.json" \
    "$repo_root/integrations/dsh/cordis.patch.yml" \
    "$repo_root/skills/reforge-analyze/SKILL.md"
do
    [ -f "$required" ] || { echo "Missing workflow source: $required" >&2; exit 1; }
done

make_temp_dir() {
    prefix=$1
    tmp_base=${TMPDIR:-/tmp}
    tmp_base=${tmp_base%/}
    mktemp -d "$tmp_base/${prefix}.XXXXXX"
}

resolve_target_abs() {
    target_path=$1
    target_parent=$(dirname "$target_path")
    target_name=$(basename "$target_path")
    mkdir -p "$target_parent"
    parent_abs=$(CDPATH= cd "$target_parent" && pwd -P)
    printf '%s/%s\n' "$parent_abs" "$target_name"
}

atomic_install_dir() {
    source_path=$1
    target_path=$2
    target_parent=$(dirname "$target_path")
    target_name=$(basename "$target_path")
    mkdir -p "$target_parent"
    parent_abs=$(CDPATH= cd "$target_parent" && pwd -P)
    target_abs="$parent_abs/$target_name"
    source_abs=$(CDPATH= cd "$source_path" && pwd -P)
    if [ "$source_abs" = "$target_abs" ]; then
        printf 'Source and target are the same folder; leaving %s unchanged\n' "$target_abs"
        return
    fi
    if [ -e "$target_abs" ] && [ "$force" -ne 1 ]; then
        echo "Installation already exists at $target_abs. Pass --force to update it." >&2
        exit 1
    fi

    stage=$(mktemp -d "$parent_abs/.$target_name.stage.XXXXXX")
    cleanup_stage="$stage"
    backup_dir=$(mktemp -d "$parent_abs/.$target_name.backup.XXXXXX")
    cleanup_backup="$backup_dir"
    cleanup_restore_target="$target_abs"

    cp -R "$source_abs"/. "$stage"/
    if [ -e "$target_abs" ]; then
        mv "$target_abs" "$backup_dir/prev"
    fi
    if mv "$stage" "$target_abs"; then
        cleanup_stage=""
        cleanup_restore_target=""
        rm -rf "$backup_dir"
        cleanup_backup=""
    else
        if [ -e "$backup_dir/prev" ] && [ ! -e "$target_abs" ]; then
            mv "$backup_dir/prev" "$target_abs"
        fi
        cleanup_restore_target=""
        exit 1
    fi
    printf 'Installed %s\n' "$target_abs"
}

write_managed_block_body() {
    block_dest=$1
    block_label=$2
    cat > "$block_dest" <<EOF
<!-- reforge:start -->
# Reforge Code Quality Guardrail

Reforge prevents architectural drift, duplicated logic, and test/config gaming through deterministic Codebase and Dataflow analyses, diff-scoped structural checks, and architectural truth tables.

Use the installed \`reforge-analyze\` skill when scanning, inspecting, or refactoring code:

- Run \`reforge check <target>\` (or \`--staged\` / \`--diff <ref>\`) before finishing or committing to catch structural regressions and anti-gaming patterns (\`config_tampering\`, \`test_weakening\`, \`coverage_regression\`).
- Run \`reforge map <target>\` for deterministic architectural truth tables with coverage receipts, or \`reforge analyze <target> --output json\` before broad cleanup or architecture recommendations.
- Read \`coverage\` and \`suppression\` (including any \`unused_config_suppressions\`) before interpreting zero findings.
- Do not add suppressions, weaken or delete \`reforge.toml\`, alter thresholds, line-golf, swallow errors, add bare waivers, or weaken/skip tests unless the user explicitly asks.

Installed for: $block_label.
<!-- reforge:end -->
EOF
}

write_cursor_rule() {
    cursor_dest=$1
    mkdir -p "$(dirname "$cursor_dest")"
    cat > "$cursor_dest" <<'EOF'
---
description: Reforge evidence-driven code quality guardrails
alwaysApply: true
---
<!-- reforge:start -->
# Reforge Code Quality Guardrail

Use Reforge for diff-scoped structural review, architectural maps, and repository-scale Codebase/Dataflow analysis:

- Run `reforge check <target>` on changed files before finishing or committing, `reforge map <target>` for architectural orientation, and `reforge analyze <target> --output json` before broad cleanup or architecture recommendations.
- Treat advisory findings as inspection prompts, not a blind zero-issue loop. Never clear findings by line-golfing, swallowing errors, adding bare waivers, slicing code into trivial pass-through wrappers, or skipping/weakening/deleting tests.
- Read `coverage` and `suppression` (including any `unused_config_suppressions`) before interpreting zero findings.
- Do not add suppressions, weaken or delete `reforge.toml`, change thresholds, install dependencies, commit, push, or open pull requests unless the user explicitly asks.
<!-- reforge:end -->
EOF
}

upsert_managed_instruction_file() {
    upsert_target=$1
    upsert_label=$2
    upsert_dir=$(dirname "$upsert_target")
    mkdir -p "$upsert_dir"
    upsert_block=$(mktemp "$upsert_dir/.reforge-block.XXXXXX")
    cleanup_block_file="$upsert_block"
    write_managed_block_body "$upsert_block" "$upsert_label"

    upsert_tmp=$(mktemp "$upsert_dir/.$(basename "$upsert_target").stage.XXXXXX")
    cleanup_tmp_file="$upsert_tmp"

    if [ ! -f "$upsert_target" ]; then
        cp "$upsert_block" "$upsert_tmp"
    else
        awk -v block_file="$upsert_block" '
            BEGIN {
                start_marker = "<!-- reforge:start -->"
                end_marker = "<!-- reforge:end -->"
                line_count = 0
            }
            {
                lines[++line_count] = $0
            }
            END {
                start_idx = 0
                end_idx = 0
                for (i = 1; i <= line_count; i++) {
                    if (start_idx == 0 && lines[i] == start_marker) {
                        start_idx = i
                    } else if (start_idx > 0 && end_idx == 0 && lines[i] == end_marker) {
                        end_idx = i
                        break
                    }
                }
                if (start_idx > 0 && end_idx > start_idx) {
                    for (i = 1; i < start_idx; i++) print lines[i]
                    while ((getline b < block_file) > 0) print b
                    close(block_file)
                    for (i = end_idx + 1; i <= line_count; i++) print lines[i]
                } else {
                    for (i = 1; i <= line_count; i++) print lines[i]
                    if (line_count > 0 && lines[line_count] != "") print ""
                    while ((getline b < block_file) > 0) print b
                    close(block_file)
                }
            }
        ' "$upsert_target" > "$upsert_tmp"
    fi

    mv -f "$upsert_tmp" "$upsert_target"
    cleanup_tmp_file=""
    rm -f "$upsert_block"
    cleanup_block_file=""
    printf 'Installed %s\n' "$upsert_target"
}

install_instruction_file() {
    instructions=$1
    agent_label=$2
    if [ "$agent_label" = cursor ]; then
        if [ -e "$instructions" ] && [ "$force" -ne 1 ]; then
            if grep -Eq "Reforge (Agent Workflow|Analysis|Code Quality Guardrail)" "$instructions" 2>/dev/null; then
                printf 'Instructions already installed at %s\n' "$instructions"
                return
            fi
            echo "Instructions already exist at $instructions. Pass --force to update it." >&2
            exit 1
        fi
        inst_dir=$(dirname "$instructions")
        mkdir -p "$inst_dir"
        instruction_tmp=$(mktemp "$inst_dir/.$(basename "$instructions").stage.XXXXXX")
        cleanup_tmp_file="$instruction_tmp"
        write_cursor_rule "$instruction_tmp"
        mv -f "$instruction_tmp" "$instructions"
        cleanup_tmp_file=""
        printf 'Installed %s\n' "$instructions"
        return
    fi
    upsert_managed_instruction_file "$instructions" "$agent_label"
}

install_skill_set() {
    dest_parent=$1
    target_skill="$dest_parent/reforge-analyze"
    if [ -e "$target_skill" ] && [ "$force" -ne 1 ] && grep -q "name: reforge-analyze" "$target_skill/SKILL.md" 2>/dev/null; then
        printf 'Skill already installed at %s\n' "$target_skill"
    else
        atomic_install_dir "$repo_root/skills/reforge-analyze" "$target_skill"
    fi
}

install_dsh_hook_bundle() {
    dsh_root=$1
    mkdir -p "$dsh_root/hooks"
    dsh_root_abs=$(CDPATH= cd "$dsh_root" && pwd -P)
    hooks_dest="$dsh_root_abs/hooks/dsh-hooks.json"
    hooks_tmp=$(mktemp "$dsh_root_abs/hooks/.dsh-hooks.json.stage.XXXXXX")
    cleanup_tmp_file="$hooks_tmp"
    cp "$repo_root/hooks/dsh-hooks.json" "$hooks_tmp"
    mv -f "$hooks_tmp" "$hooks_dest"
    cleanup_tmp_file=""

    target_file="$dsh_root_abs/cordis.patch.reforge.yml"
    if [ -e "$target_file" ] && [ "$force" -ne 1 ]; then
        if grep -q "dsh-hooks-claude-code" "$target_file" 2>/dev/null && ! grep -q "__REFORGE_DSH_" "$target_file" 2>/dev/null; then
            printf 'DSH hook example already installed at %s\n' "$target_file"
            return
        fi
        if ! grep -q "dsh-hooks-claude-code" "$target_file" 2>/dev/null; then
            echo "DSH hook example already exists at $target_file. Pass --force to update it." >&2
            exit 1
        fi
    fi

    tmp_file=$(mktemp "$dsh_root_abs/.cordis.patch.reforge.yml.stage.XXXXXX")
    cleanup_tmp_file="$tmp_file"
    awk -v cfg="$hooks_dest" -v root="$dsh_root_abs" '
        {
            while ((i = index($0, "__REFORGE_DSH_HOOKS_CONFIG__")) > 0) {
                $0 = substr($0, 1, i - 1) cfg substr($0, i + 28)
            }
            while ((i = index($0, "__REFORGE_DSH_PLUGIN_ROOT__")) > 0) {
                $0 = substr($0, 1, i - 1) root substr($0, i + 27)
            }
            print
        }
    ' "$repo_root/integrations/dsh/cordis.patch.yml" > "$tmp_file"
    mv -f "$tmp_file" "$target_file"
    cleanup_tmp_file=""
    printf 'Installed %s\n' "$target_file"
}

install_agy_plugin() {
    target_plugin_dir=$1
    stage_source=$(make_temp_dir "reforge-agy-plugin")
    cleanup_stage_source="$stage_source"
    mkdir -p "$stage_source/rules" "$stage_source/skills"
    cp "$repo_root/.antigravity-plugin/plugin.json" "$stage_source/plugin.json"
    cp "$repo_root/hooks.json" "$stage_source/hooks.json"
    write_managed_block_body "$stage_source/rules/AGENTS.md" agy
    cp -R "$repo_root/skills/reforge-analyze" "$stage_source/skills/reforge-analyze"
    atomic_install_dir "$stage_source" "$target_plugin_dir"
    rm -rf "$stage_source"
    cleanup_stage_source=""
}

install_claude_plugin() {
    target_plugin_dir=$1
    stage_source=$(make_temp_dir "reforge-claude-plugin")
    cleanup_stage_source="$stage_source"
    mkdir -p "$stage_source/.claude-plugin" "$stage_source/hooks" "$stage_source/skills"
    cp "$repo_root/.claude-plugin/plugin.json" "$stage_source/.claude-plugin/plugin.json"
    cp "$repo_root/hooks/hooks.json" "$stage_source/hooks/hooks.json"
    cp -R "$repo_root/skills/reforge-analyze" "$stage_source/skills/reforge-analyze"
    atomic_install_dir "$stage_source" "$target_plugin_dir"
    rm -rf "$stage_source"
    cleanup_stage_source=""
}

default_global_agent_base() {
    home_dir=${HOME:?HOME is required}
    case "$1" in
        claude) printf '%s\n' "${CLAUDE_HOME:-$home_dir/.claude}" ;;
        agy) printf '%s\n' "${AGY_CONFIG_HOME:-$home_dir/.gemini/config}" ;;
        dsh) printf '%s\n' "${DSH_HOME:-$home_dir/.dsh}" ;;
        gemini) printf '%s\n' "$home_dir/.gemini" ;;
        opencode) printf '%s\n' "${XDG_CONFIG_HOME:-$home_dir/.config}/opencode" ;;
        codebuddy) printf '%s\n' "$home_dir/.codebuddy" ;;
        cursor) printf '%s\n' "$home_dir/.cursor" ;;
        generic) printf '%s\n' "$home_dir/.agents" ;;
        codex) printf '%s\n' "${CODEX_HOME:-$home_dir/.codex}" ;;
    esac
}

portable_agent_base() {
    selected_agent=$1
    use_root_override=${2:-1}
    if [ -n "$project_dir" ]; then
        printf '%s\n' "$project_dir"
        return
    fi
    if [ "$use_root_override" -eq 1 ] && [ -n "$root_dir" ]; then
        printf '%s\n' "$root_dir"
        return
    fi
    default_global_agent_base "$selected_agent"
}

portable_agent_instruction_path() {
    base=$2
    case "$1" in
        claude) printf '%s\n' "$base/CLAUDE.md" ;;
        gemini) printf '%s\n' "$base/GEMINI.md" ;;
        dsh|opencode|generic|codex) printf '%s\n' "$base/AGENTS.md" ;;
        codebuddy) printf '%s\n' "$base/CODEBUDDY.md" ;;
        cursor)
            if [ -n "$project_dir" ]; then
                printf '%s\n' "$base/.cursor/rules/reforge.mdc"
            else
                printf '%s\n' "$base/rules/reforge.mdc"
            fi
            ;;
    esac
}

portable_agent_skills_path() {
    case "$1" in
        gemini|cursor) printf '\n' ;;
        claude|dsh|opencode|codebuddy|generic|codex)
            if [ -z "$project_dir" ]; then
                printf '%s\n' "$2/skills"
            elif [ "$1" = "generic" ] || [ "$1" = "codex" ]; then
                printf '%s\n' "$2/.agents/skills"
            else
                printf '%s\n' "$2/.$1/skills"
            fi
            ;;
    esac
}

install_codex_global() {
    allow_explicit=$1
    codex_base=$(portable_agent_base codex "$allow_explicit")
    target_plugin="$codex_base/plugins/reforge"
    target_skills="$codex_base/skills"
    if [ "$allow_explicit" -eq 1 ]; then
        [ -z "$explicit_plugin_dir" ] || target_plugin="$explicit_plugin_dir"
        [ -z "$explicit_skills_dir" ] || target_skills="$explicit_skills_dir"
    fi

    if [ "$mode" = plugin ]; then
        stage_source=$(make_temp_dir "reforge-codex-plugin")
        cleanup_stage_source="$stage_source"
        mkdir -p "$stage_source/.codex-plugin" "$stage_source/skills"
        cp "$repo_root/.codex-plugin/plugin.json" "$repo_root/.codex-plugin/bundle.json" "$stage_source/.codex-plugin/"
        cp -R "$repo_root/skills/reforge-analyze" "$stage_source/skills/reforge-analyze"
        atomic_install_dir "$stage_source" "$target_plugin"
        rm -rf "$stage_source"
        cleanup_stage_source=""
    else
        atomic_install_dir "$repo_root/skills/reforge-analyze" "$target_skills/reforge-analyze"
    fi
}

install_agy_agent() {
    allow_explicit=$1
    base=$(portable_agent_base agy "$allow_explicit")
    if [ -n "$project_dir" ]; then
        if [ "$mode" = plugin ]; then
            install_agy_plugin "$project_dir/.agents/plugins/reforge"
        else
            install_instruction_file "$project_dir/AGENTS.md" agy
            install_skill_set "$project_dir/.agents/skills"
        fi
        return
    fi

    if [ "$mode" = plugin ]; then
        target_plugin="$base/plugins/reforge"
        if [ "$allow_explicit" -eq 1 ] && [ -n "$explicit_plugin_dir" ]; then
            target_plugin="$explicit_plugin_dir"
        fi
        install_agy_plugin "$target_plugin"
    else
        target_skills="$base/skills"
        if [ "$allow_explicit" -eq 1 ] && [ -n "$explicit_skills_dir" ]; then
            target_skills="$explicit_skills_dir"
        fi
        install_skill_set "$target_skills"
    fi
}

try_install_claude_global_plugin() {
    allow_explicit=$1
    base=$2
    if [ "$allow_explicit" -ne 1 ] || [ -n "$project_dir" ] || [ "$mode" != plugin ]; then
        return 1
    fi
    if [ -n "$explicit_plugin_dir" ]; then
        install_claude_plugin "$explicit_plugin_dir"
        return 0
    fi
    if [ "$explicit_mode" -eq 1 ]; then
        install_claude_plugin "$base/plugins/reforge"
        return 0
    fi
    return 1
}

install_dsh_hook_for_scope() {
    base=$1
    if [ -n "$project_dir" ]; then
        install_dsh_hook_bundle "$project_dir/.dsh"
    else
        install_dsh_hook_bundle "$base"
    fi
}

install_portable_agent() {
    selected=$1
    allow_explicit=${2:-0}

    if [ "$selected" = agy ]; then
        install_agy_agent "$allow_explicit"
        return
    fi

    if [ "$selected" = codex ] && [ -z "$project_dir" ]; then
        install_codex_global "$allow_explicit"
        return
    fi

    base=$(portable_agent_base "$selected" "$allow_explicit")

    if [ "$selected" = claude ] && try_install_claude_global_plugin "$allow_explicit" "$base"; then
        return
    fi

    instructions=$(portable_agent_instruction_path "$selected" "$base")
    skills=$(portable_agent_skills_path "$selected" "$base")
    if [ -z "$project_dir" ] && [ "$allow_explicit" -eq 1 ] && [ -n "$explicit_skills_dir" ] && [ -n "$skills" ]; then
        skills="$explicit_skills_dir"
    fi

    install_instruction_file "$instructions" "$selected"
    [ -z "$skills" ] || install_skill_set "$skills"
    [ "$selected" != dsh ] || install_dsh_hook_for_scope "$base"
}

if [ "$agent" = all ]; then
    for portable_agent in claude codex agy dsh gemini opencode codebuddy cursor generic; do
        install_portable_agent "$portable_agent" 0
    done
else
    install_portable_agent "$agent" 1
fi

if [ "$install_cli" -eq 1 ]; then
    command -v cargo >/dev/null 2>&1 || { echo "cargo is required; pass --skip-cli to omit the CLI" >&2; exit 1; }
    cargo install --path "$repo_root/tools/reforge" --locked
fi
