#!/usr/bin/env sh
set -eu

mode=plugin
force=0
install_cli=1
install_agent=1
with_unity=0
with_guard=0
plugin_dir=""
skills_dir=""
agent_dir=""
agent=codex
project_dir=""
root_dir=""

usage() {
    cat <<'EOF'
Usage: scripts/install-agent-workflow.sh [options]

  --plugin                    Install the standard plugin (default).
  --skills-only               Install skills without the plugin manifest.
  --plugin-dir DIR            Exact plugin destination (codex, agy, or claude).
  --skills-dir DIR            Exact skills parent directory.
  --agent-dir DIR             Exact custom-agent parent directory.
  --skip-agent                Do not install the investigator agent.
  --skip-cli                  Do not install the Reforge CLI.
  --install-cli               Install the Reforge CLI (default).
  --force                     Atomically replace an existing installation.
  --with-unity                Also install the optional Unity analyzer CLI.
  --with-guard                Also install the workflow CLI and plan/apply/verify skills.
  --agent NAME                Target agent: codex, claude, agy, dsh, gemini,
                              opencode, codebuddy, cursor, generic, or all.
  --project-dir DIR           Install project-local files into DIR.
  --root-dir DIR              Override the selected agent's global root/config dir.
  -h, --help                  Print this help and exit.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --plugin) mode=plugin; shift ;;
        --skills-only) mode=skills; shift ;;
        --plugin-dir) plugin_dir="${2:?missing --plugin-dir value}"; shift 2 ;;
        --skills-dir) skills_dir="${2:?missing --skills-dir value}"; shift 2 ;;
        --agent-dir) agent_dir="${2:?missing --agent-dir value}"; shift 2 ;;
        --skip-agent) install_agent=0; shift ;;
        --skip-cli) install_cli=0; shift ;;
        --install-cli) install_cli=1; shift ;;
        --force) force=1; shift ;;
        --with-unity) with_unity=1; shift ;;
        --with-guard) with_guard=1; shift ;;
        --agent) agent="${2:?missing --agent value}"; shift 2 ;;
        --project-dir) project_dir="${2:?missing --project-dir value}"; shift 2 ;;
        --root-dir) root_dir="${2:?missing --root-dir value}"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
done

case "$agent" in codex|claude|agy|dsh|gemini|opencode|codebuddy|cursor|generic|all) ;; *) echo "Unsupported agent: $agent" >&2; exit 2;; esac
script_dir=$(CDPATH= cd "$(dirname "$0")" && pwd -P)
repo_root=$(CDPATH= cd "$script_dir/.." && pwd -P)
explicit_plugin_dir="$plugin_dir"
explicit_skills_dir="$skills_dir"
codex_root=${CODEX_HOME:-${HOME:?HOME is required}/.codex}
[ -n "$root_dir" ] && codex_root="$root_dir"
[ -n "$skills_dir" ] || skills_dir="$codex_root/skills"
[ -n "$agent_dir" ] || agent_dir="$codex_root/agents"
[ -n "$plugin_dir" ] || plugin_dir="$codex_root/plugins/reforge"

for required in \
    "$repo_root/.codex-plugin/plugin.json" \
    "$repo_root/.codex-plugin/bundle.json" \
    "$repo_root/.claude-plugin/plugin.json" \
    "$repo_root/.antigravity-plugin/plugin.json" \
    "$repo_root/hooks.json" \
    "$repo_root/hooks/hooks.json" \
    "$repo_root/hooks/stop-common.sh" \
    "$repo_root/hooks/json-top-field.awk" \
    "$repo_root/hooks/json-escape.awk" \
    "$repo_root/hooks/reforge-agy-stop.sh" \
    "$repo_root/hooks/reforge-claude-stop.sh" \
    "$repo_root/integrations/dsh/cordis.patch.yml" \
    "$repo_root/skills/reforge-analyze/SKILL.md"
do
    [ -f "$required" ] || { echo "Missing workflow source: $required" >&2; exit 1; }
done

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
    stage="$parent_abs/.$target_name.stage.$$"
    backup="$parent_abs/.$target_name.backup.$$"
    trap 'rm -rf "$stage" "$backup"' EXIT HUP INT TERM
    mkdir "$stage"
    cp -R "$source_abs"/. "$stage"/
    if [ -e "$target_abs" ]; then mv "$target_abs" "$backup"; fi
    if mv "$stage" "$target_abs"; then
        [ ! -e "$backup" ] || rm -rf "$backup"
    else
        [ ! -e "$backup" ] || mv "$backup" "$target_abs"
        exit 1
    fi
    trap - EXIT HUP INT TERM
    printf 'Installed %s\n' "$target_abs"
}

selected_skills() {
    printf '%s\n' reforge-analyze
    if [ "$with_guard" -eq 1 ]; then
        printf '%s\n' reforge-plan reforge-apply reforge-verify
    fi
}

skill_source_for() {
    if [ "$1" = reforge-analyze ]; then
        printf '%s\n' "$repo_root/skills/reforge-analyze"
    else
        printf '%s\n' "$repo_root/tools/reforge-workflow/skills/$1"
    fi
}

write_agent_instructions() {
    target_file=$1
    label=$2
    mkdir -p "$(dirname "$target_file")"
    cat > "$target_file" <<EOF
# Reforge Analysis

Reforge analyzes refactoring evidence through Codebase and Dataflow analyses, diff-scoped structural checks, and architectural truth tables. Unity is an optional analyzer and the approval workflow is an optional guard.

Use the installed Reforge skills when the user asks to scan, inspect, plan, apply, or verify maintainability/refactoring work:

- \`reforge-analyze\`: run \`reforge check <target>\` for diff-scoped structural/anti-gaming checks, \`reforge map <target>\` for architectural truth tables, or \`reforge analyze <target> --output json\` before broad cleanup or architecture recommendations.
- If the optional guard was explicitly installed, \`reforge-plan\`, \`reforge-apply\`, and \`reforge-verify\` manage its approval artifacts. They are not prerequisites for analysis.

Keep Reforge workflow artifacts durable and schema-valid. Do not add suppressions, weaken \`reforge.toml\`, change thresholds, install dependencies, commit, push, or open pull requests unless the user explicitly asks.

Installed for: $label.
EOF
}

write_cursor_rule() {
    target_file=$1
    mkdir -p "$(dirname "$target_file")"
    cat > "$target_file" <<'EOF'
---
description: Reforge evidence-driven refactoring workflow
alwaysApply: true
---
# Reforge Analysis

Use Reforge for maintainability/refactoring scans, diff-scoped checks, and approval-gated refactor workflows.

- Run `reforge check <target>` on changed files and `reforge analyze <target> --output json` before broad cleanup or architecture recommendations.
- Only when the optional guard was explicitly installed, use `reforge-workflow` artifact v6 commands for approval-gated changes.
- Do not edit source during planning. Edit only after an explicit approved Reforge workflow exists.
- Keep workflow artifacts durable and schema-valid.
- Do not add suppressions, weaken `reforge.toml`, change thresholds, install dependencies, commit, push, or open pull requests unless the user explicitly asks.
EOF
}

install_skill_set() {
    dest_parent=$1
    for skill in $(selected_skills); do
        target_skill="$dest_parent/$skill"
        if [ -e "$target_skill" ] && [ "$force" -ne 1 ] && grep -q "name: $skill" "$target_skill/SKILL.md" 2>/dev/null; then
            printf 'Skill already installed at %s\n' "$target_skill"
        else
            atomic_install_dir "$(skill_source_for "$skill")" "$target_skill"
        fi
    done
}

install_instruction_file() {
    instructions=$1
    agent_label=$2
    if [ -e "$instructions" ] && [ "$force" -ne 1 ]; then
        if grep -Eq "Reforge (Agent Workflow|Analysis)" "$instructions" 2>/dev/null; then
            printf 'Instructions already installed at %s\n' "$instructions"
            return
        fi
        echo "Instructions already exist at $instructions. Pass --force to update it." >&2
        exit 1
    fi
    mkdir -p "$(dirname "$instructions")"
    instruction_tmp="$(dirname "$instructions")/.$(basename "$instructions").stage.$$"
    if [ "$agent_label" = cursor ]; then
        write_cursor_rule "$instruction_tmp"
    else
        write_agent_instructions "$instruction_tmp" "$agent_label"
    fi
    mv "$instruction_tmp" "$instructions"
    printf 'Installed %s\n' "$instructions"
}

install_dsh_hook_example() {
    target_file=$1
    if [ -e "$target_file" ] && [ "$force" -ne 1 ]; then
        if grep -q "dsh-hooks-claude-code" "$target_file" 2>/dev/null; then
            printf 'DSH hook example already installed at %s\n' "$target_file"
            return
        fi
        echo "DSH hook example already exists at $target_file. Pass --force to update it." >&2
        exit 1
    fi
    mkdir -p "$(dirname "$target_file")"
    tmp_file="$(dirname "$target_file")/.$(basename "$target_file").stage.$$"
    cp "$repo_root/integrations/dsh/cordis.patch.yml" "$tmp_file"
    mv "$tmp_file" "$target_file"
    printf 'Installed %s\n' "$target_file"
}

copy_stop_hook_helpers() {
    dest_hooks=$1
    cp "$repo_root/hooks/stop-common.sh" "$dest_hooks/stop-common.sh"
    cp "$repo_root/hooks/json-top-field.awk" "$dest_hooks/json-top-field.awk"
    cp "$repo_root/hooks/json-escape.awk" "$dest_hooks/json-escape.awk"
    chmod +x "$dest_hooks/stop-common.sh"
}

install_agy_plugin() {
    target_plugin_dir=$1
    stage_source=$(mktemp -d)
    mkdir -p "$stage_source/hooks" "$stage_source/rules" "$stage_source/skills"
    cp "$repo_root/.antigravity-plugin/plugin.json" "$stage_source/plugin.json"
    cp "$repo_root/hooks.json" "$stage_source/hooks.json"
    copy_stop_hook_helpers "$stage_source/hooks"
    cp "$repo_root/hooks/reforge-agy-stop.sh" "$stage_source/hooks/reforge-agy-stop.sh"
    chmod +x "$stage_source/hooks/reforge-agy-stop.sh"
    write_agent_instructions "$stage_source/rules/AGENTS.md" agy
    for skill in $(selected_skills); do
        cp -R "$(skill_source_for "$skill")" "$stage_source/skills/$skill"
    done
    atomic_install_dir "$stage_source" "$target_plugin_dir"
    rm -rf "$stage_source"
}

install_claude_plugin() {
    target_plugin_dir=$1
    stage_source=$(mktemp -d)
    mkdir -p "$stage_source/.claude-plugin" "$stage_source/hooks" "$stage_source/skills"
    cp "$repo_root/.claude-plugin/plugin.json" "$stage_source/.claude-plugin/plugin.json"
    cp "$repo_root/hooks/hooks.json" "$stage_source/hooks/hooks.json"
    copy_stop_hook_helpers "$stage_source/hooks"
    cp "$repo_root/hooks/reforge-claude-stop.sh" "$stage_source/hooks/reforge-claude-stop.sh"
    chmod +x "$stage_source/hooks/reforge-claude-stop.sh"
    for skill in $(selected_skills); do
        cp -R "$(skill_source_for "$skill")" "$stage_source/skills/$skill"
    done
    atomic_install_dir "$stage_source" "$target_plugin_dir"
    rm -rf "$stage_source"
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
        codex) printf '%s\n' "$codex_root" ;;
    esac
}

portable_agent_base() {
    if [ -n "$project_dir" ]; then
        printf '%s\n' "$project_dir"
        return
    fi
    if [ -n "$root_dir" ]; then
        printf '%s\n' "$root_dir"
        return
    fi
    default_global_agent_base "$1"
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

install_agy_agent() {
    allow_explicit=$1
    base=$(portable_agent_base agy)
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

install_portable_agent() {
    selected=$1
    allow_explicit=${2:-0}

    if [ "$selected" = agy ]; then
        install_agy_agent "$allow_explicit"
        return
    fi

    if [ "$selected" = claude ] && [ "$allow_explicit" -eq 1 ] && [ -n "$explicit_plugin_dir" ] && [ -z "$project_dir" ] && [ "$mode" = plugin ]; then
        install_claude_plugin "$explicit_plugin_dir"
        return
    fi

    base=$(portable_agent_base "$selected")
    instructions=$(portable_agent_instruction_path "$selected" "$base")
    skills=$(portable_agent_skills_path "$selected" "$base")

    install_instruction_file "$instructions" "$selected"
    [ -z "$skills" ] || install_skill_set "$skills"

    if [ "$selected" = dsh ]; then
        if [ -n "$project_dir" ]; then
            install_dsh_hook_example "$project_dir/.dsh/cordis.patch.reforge.yml"
        else
            install_dsh_hook_example "$base/cordis.patch.reforge.yml"
        fi
    fi
}

if [ "$agent" = all ]; then
    for portable_agent in claude codex agy dsh gemini opencode codebuddy cursor generic; do
        root_dir="" install_portable_agent "$portable_agent" 0
    done
elif [ "$agent" != codex ] || [ -n "$project_dir" ]; then
    install_portable_agent "$agent" 1
else
if [ "$mode" = plugin ]; then
    stage_source=$(mktemp -d)
    mkdir -p "$stage_source/.codex-plugin" "$stage_source/skills" "$stage_source/.codex/agents"
    cp "$repo_root/.codex-plugin/plugin.json" "$repo_root/.codex-plugin/bundle.json" "$stage_source/.codex-plugin/"
    for skill in $(selected_skills); do cp -R "$(skill_source_for "$skill")" "$stage_source/skills/$skill"; done
    if [ "$install_agent" -eq 1 ]; then cp "$repo_root/tools/reforge-workflow/agents/reforge-investigator.toml" "$stage_source/.codex/agents/"; fi
    atomic_install_dir "$stage_source" "$plugin_dir"
    rm -rf "$stage_source"
else
    for skill in $(selected_skills); do atomic_install_dir "$(skill_source_for "$skill")" "$skills_dir/$skill"; done
    if [ "$install_agent" -eq 1 ]; then
        mkdir -p "$agent_dir"
        agent_target="$agent_dir/reforge-investigator.toml"
        if [ -e "$agent_target" ] && [ "$force" -ne 1 ]; then echo "Agent already exists at $agent_target. Pass --force to update it." >&2; exit 1; fi
        agent_stage="$agent_dir/.reforge-investigator.toml.stage.$$"
        cp "$repo_root/tools/reforge-workflow/agents/reforge-investigator.toml" "$agent_stage"
        mv "$agent_stage" "$agent_target"
    fi
fi
fi

if [ "$install_cli" -eq 1 ]; then
    command -v cargo >/dev/null 2>&1 || { echo "cargo is required; pass --skip-cli to omit the CLI" >&2; exit 1; }
    cargo install --path "$repo_root/tools/reforge" --locked
    if [ "$with_unity" -eq 1 ]; then cargo install --path "$repo_root/tools/reforge-unity" --locked; fi
    if [ "$with_guard" -eq 1 ]; then cargo install --path "$repo_root/tools/reforge-workflow" --locked; fi
fi
