#!/usr/bin/env sh
set -eu
script_dir=$(CDPATH= cd "$(dirname "$0")" && pwd -P)
repo_root=$(CDPATH= cd "$script_dir/.." && pwd -P)
workflow_installer="$script_dir/install-agent-workflow.sh"

version=${REFORGE_EXPECTED_VERSION:-$(awk '
    $0 == "[workspace.package]" { in_package = 1; next }
    /^\[/ && in_package { in_package = 0 }
    in_package && $1 == "version" { gsub(/"/, "", $3); print $3; exit }
' "$repo_root/Cargo.toml")}
test -n "$version"

tmp_base=${TMPDIR:-/tmp}
tmp_base=${tmp_base%/}
test_root=$(mktemp -d "$tmp_base/reforge-workflow-test.XXXXXX")
trap 'rm -rf "$test_root"' EXIT HUP INT TERM

run_workflow_installer() {
    "$workflow_installer" "$@"
}

assert_valid_json() {
    json_path=$1
    if command -v python3 >/dev/null 2>&1 && python3 -c 'import json' >/dev/null 2>&1; then
        python3 -c 'import json, sys; json.load(sys.stdin)' < "$json_path"
    elif command -v python >/dev/null 2>&1 && python -c 'import json' >/dev/null 2>&1; then
        python -c 'import json, sys; json.load(sys.stdin)' < "$json_path"
    elif command -v jq >/dev/null 2>&1; then
        jq empty < "$json_path" >/dev/null
    elif command -v node >/dev/null 2>&1; then
        node -e 'JSON.parse(require("node:fs").readFileSync(0, "utf8"))' < "$json_path"
    fi
}

help_output=$(run_workflow_installer --help)
printf '%s\n' "$help_output" | grep -q '^Usage: scripts/install-agent-workflow.sh \[options\]$'
printf '%s\n' "$help_output" | grep -q -- '-h, --help'
printf '%s\n' "$help_output" | grep -q 'agy, dsh'
run_workflow_installer -h >/dev/null

# Validate repo manifests and native hook definitions
for json_file in \
    "$repo_root/.codex-plugin/plugin.json" \
    "$repo_root/.codex-plugin/bundle.json" \
    "$repo_root/.claude-plugin/plugin.json" \
    "$repo_root/.claude-plugin/marketplace.json" \
    "$repo_root/.antigravity-plugin/plugin.json" \
    "$repo_root/hooks.json" \
    "$repo_root/hooks/hooks.json" \
    "$repo_root/hooks/dsh-hooks.json"
do
    test -f "$json_file"
    assert_valid_json "$json_file"
done
grep -q "\"version\": \"$version\"" "$repo_root/.codex-plugin/plugin.json"
grep -q "\"cli_version\": \"$version\"" "$repo_root/.codex-plugin/bundle.json"
grep -q '"report_schema": 28' "$repo_root/.codex-plugin/bundle.json"
grep -q "\"version\": \"$version\"" "$repo_root/.claude-plugin/plugin.json"
grep -q "\"version\": \"$version\"" "$repo_root/.claude-plugin/marketplace.json"
grep -q "\"version\": \"$version\"" "$repo_root/.antigravity-plugin/plugin.json"
grep -Fq 'reforge hook stop --agent agy' "$repo_root/hooks.json"
grep -Fq 'reforge hook stop --agent claude' "$repo_root/hooks/hooks.json"
grep -Fq 'reforge hook stop --agent dsh' "$repo_root/hooks/dsh-hooks.json"
grep -q 'dsh-hooks-claude-code' "$repo_root/integrations/dsh/cordis.patch.yml"

# Ensure obsolete shell/AWK/PS1 hook scripts are gone
for removed in \
    "$repo_root/hooks/json-top-field.awk" \
    "$repo_root/hooks/json-escape.awk" \
    "$repo_root/hooks/stop-common.sh" \
    "$repo_root/hooks/reforge-agy-stop.sh" \
    "$repo_root/hooks/reforge-claude-stop.sh" \
    "$repo_root/hooks/reforge-stop.ps1"
do
    test ! -e "$removed"
done

run_workflow_installer --skills-only --skills-dir "$test_root/skills" --skip-cli
test -f "$test_root/skills/reforge-analyze/SKILL.md"
test ! -e "$test_root/skills/reforge-plan"
grep -q "CLI \`$version\`," "$test_root/skills/reforge-analyze/SKILL.md"
grep -q 'report schema `28`' "$test_root/skills/reforge-analyze/SKILL.md"
if grep -Eqi 'artifact schema 6|reforge-workflow|legacy issue envelope|schema-v3 InvestigationArtifact' "$test_root/skills/reforge-analyze/SKILL.md"; then
    echo "installed skill contains stale v0.4 workflow contract" >&2
    exit 1
fi

if run_workflow_installer --skills-only --skills-dir "$test_root/skills" --skip-cli 2>/dev/null; then
    echo "update without --force unexpectedly succeeded" >&2
    exit 1
fi
run_workflow_installer --skills-only --skills-dir "$test_root/skills" --skip-cli --force

if run_workflow_installer --agent claude --plugin-dir "$test_root/bad-combo" --skills-only --skip-cli 2>/dev/null; then
    echo "--plugin-dir combined with --skills-only unexpectedly succeeded" >&2
    exit 1
fi

run_workflow_installer --plugin --plugin-dir "$test_root/plugin" --skip-cli
test -f "$test_root/plugin/.codex-plugin/plugin.json"
test -f "$test_root/plugin/.codex-plugin/bundle.json"
test ! -e "$test_root/plugin/.codex/agents/reforge-investigator.toml"
grep -q '"report_schema": 28' "$test_root/plugin/.codex-plugin/bundle.json"
grep -q "\"cli_version\": \"$version\"" "$test_root/plugin/.codex-plugin/bundle.json"
grep -q "CLI \`$version\`," "$test_root/plugin/skills/reforge-analyze/SKILL.md"
grep -q 'report schema `28`' "$test_root/plugin/skills/reforge-analyze/SKILL.md"

# CRITICAL: Managed-block upsert preserves existing user instructions in CLAUDE.md, GEMINI.md, AGENTS.md
preserve_proj="$test_root/preserve-project"
mkdir -p "$preserve_proj"
cat > "$preserve_proj/CLAUDE.md" <<'EOF'
# Team Claude Instructions
Never deploy on Fridays.
EOF
cat > "$preserve_proj/GEMINI.md" <<'EOF'
# Team Gemini Instructions
Keep prompts concise.
EOF
cat > "$preserve_proj/AGENTS.md" <<'EOF'
# Existing Repository Rules
Run unit tests before commit.
EOF

run_workflow_installer --agent claude --project-dir "$preserve_proj" --skip-cli
run_workflow_installer --agent gemini --project-dir "$preserve_proj" --skip-cli
run_workflow_installer --agent generic --project-dir "$preserve_proj" --skip-cli

grep -Fq '# Team Claude Instructions' "$preserve_proj/CLAUDE.md"
grep -Fq 'Never deploy on Fridays.' "$preserve_proj/CLAUDE.md"
grep -Fq '<!-- reforge:start -->' "$preserve_proj/CLAUDE.md"
grep -Fq '<!-- reforge:end -->' "$preserve_proj/CLAUDE.md"

grep -Fq '# Team Gemini Instructions' "$preserve_proj/GEMINI.md"
grep -Fq 'Keep prompts concise.' "$preserve_proj/GEMINI.md"
grep -Fq '<!-- reforge:start -->' "$preserve_proj/GEMINI.md"

grep -Fq '# Existing Repository Rules' "$preserve_proj/AGENTS.md"
grep -Fq 'Run unit tests before commit.' "$preserve_proj/AGENTS.md"
grep -Fq '<!-- reforge:start -->' "$preserve_proj/AGENTS.md"

# Append trailing user notes after managed block and re-run with --force: both before and after must survive verbatim
printf '\n# Trailing Local Note\nKeep this footer.\n' >> "$preserve_proj/CLAUDE.md"
run_workflow_installer --agent claude --project-dir "$preserve_proj" --force --skip-cli
grep -Fq '# Team Claude Instructions' "$preserve_proj/CLAUDE.md"
grep -Fq 'Never deploy on Fridays.' "$preserve_proj/CLAUDE.md"
grep -Fq '# Trailing Local Note' "$preserve_proj/CLAUDE.md"
grep -Fq 'Keep this footer.' "$preserve_proj/CLAUDE.md"
start_count=$(grep -c '^<!-- reforge:start -->$' "$preserve_proj/CLAUDE.md")
test "$start_count" -eq 1

# Claude plugin staging (native hook command, zero sh/PS1 scripts)
run_workflow_installer --agent claude --plugin-dir "$test_root/claude-plugin" --skip-cli
test -f "$test_root/claude-plugin/.claude-plugin/plugin.json"
test -f "$test_root/claude-plugin/hooks/hooks.json"
test -f "$test_root/claude-plugin/skills/reforge-analyze/SKILL.md"
assert_valid_json "$test_root/claude-plugin/.claude-plugin/plugin.json"
assert_valid_json "$test_root/claude-plugin/hooks/hooks.json"
grep -Fq 'reforge hook stop --agent claude' "$test_root/claude-plugin/hooks/hooks.json"

run_workflow_installer --agent claude --plugin --root-dir "$test_root/claude-plugin-root" --skip-cli
test -f "$test_root/claude-plugin-root/plugins/reforge/.claude-plugin/plugin.json"
test -f "$test_root/claude-plugin-root/plugins/reforge/hooks/hooks.json"
test ! -e "$test_root/claude-plugin-root/CLAUDE.md"

# Antigravity (agy) global plugin, skills-only, and project-local
run_workflow_installer --agent agy --root-dir "$test_root/agy-global" --skip-cli
test -f "$test_root/agy-global/plugins/reforge/plugin.json"
test -f "$test_root/agy-global/plugins/reforge/hooks.json"
test -f "$test_root/agy-global/plugins/reforge/rules/AGENTS.md"
test -f "$test_root/agy-global/plugins/reforge/skills/reforge-analyze/SKILL.md"
assert_valid_json "$test_root/agy-global/plugins/reforge/plugin.json"
assert_valid_json "$test_root/agy-global/plugins/reforge/hooks.json"
grep -Fq 'reforge hook stop --agent agy' "$test_root/agy-global/plugins/reforge/hooks.json"

run_workflow_installer --agent agy --skills-only --root-dir "$test_root/agy-skills-only" --skip-cli
test -f "$test_root/agy-skills-only/skills/reforge-analyze/SKILL.md"
test ! -e "$test_root/agy-skills-only/plugins"

# Default global Antigravity path when AGY_CONFIG_HOME is unset (~/.gemini/config)
agy_default_home="$test_root/agy-default-home"
mkdir -p "$agy_default_home"
env -u AGY_CONFIG_HOME HOME="$agy_default_home" \
    "$workflow_installer" --agent agy --skills-only --skip-cli
test -f "$agy_default_home/.gemini/config/skills/reforge-analyze/SKILL.md"

run_workflow_installer --agent agy --project-dir "$test_root/agy-project" --skip-cli
test -f "$test_root/agy-project/.agents/plugins/reforge/plugin.json"
test -f "$test_root/agy-project/.agents/plugins/reforge/hooks.json"
test -f "$test_root/agy-project/.agents/plugins/reforge/rules/AGENTS.md"
test -f "$test_root/agy-project/.agents/plugins/reforge/skills/reforge-analyze/SKILL.md"
assert_valid_json "$test_root/agy-project/.agents/plugins/reforge/hooks.json"
grep -Fq 'reforge hook stop --agent agy' "$test_root/agy-project/.agents/plugins/reforge/hooks.json"

# DeepSeek Harness (dsh) global + project-local with real path substitution and no clobbering
mkdir -p "$test_root/dsh-global"
printf '%s\n' '# existing user patch' > "$test_root/dsh-global/cordis.patch.yml"
run_workflow_installer --agent dsh --root-dir "$test_root/dsh-global" --skip-cli
test -f "$test_root/dsh-global/AGENTS.md"
test -f "$test_root/dsh-global/skills/reforge-analyze/SKILL.md"
test -f "$test_root/dsh-global/hooks/dsh-hooks.json"
test -f "$test_root/dsh-global/cordis.patch.reforge.yml"
assert_valid_json "$test_root/dsh-global/hooks/dsh-hooks.json"
grep -Fq 'reforge hook stop --agent dsh' "$test_root/dsh-global/hooks/dsh-hooks.json"
grep -Fq '# existing user patch' "$test_root/dsh-global/cordis.patch.yml"
grep -Fq 'dsh-global/hooks/dsh-hooks.json' "$test_root/dsh-global/cordis.patch.reforge.yml"
if grep -Eq '/absolute/path/to/reforge-repo|__REFORGE_DSH_' "$test_root/dsh-global/cordis.patch.reforge.yml"; then
    echo "DSH config still contains placeholder paths" >&2
    exit 1
fi

mkdir -p "$test_root/dsh-project/.dsh"
printf '%s\n' '# existing project patch' > "$test_root/dsh-project/.dsh/cordis.patch.yml"
run_workflow_installer --agent dsh --project-dir "$test_root/dsh-project" --skip-cli
test -f "$test_root/dsh-project/AGENTS.md"
test -f "$test_root/dsh-project/.dsh/skills/reforge-analyze/SKILL.md"
test -f "$test_root/dsh-project/.dsh/hooks/dsh-hooks.json"
test -f "$test_root/dsh-project/.dsh/cordis.patch.reforge.yml"
grep -Fq '# existing project patch' "$test_root/dsh-project/.dsh/cordis.patch.yml"
grep -Fq '.dsh/hooks/dsh-hooks.json' "$test_root/dsh-project/.dsh/cordis.patch.reforge.yml"

# Cursor rule must not contain stale approval-workflow blocking wording
run_workflow_installer --agent cursor --project-dir "$test_root/cursor-project" --skip-cli
test -f "$test_root/cursor-project/.cursor/rules/reforge.mdc"
if grep -Eqi 'reforge-workflow|artifact v6|Do not edit source during planning' "$test_root/cursor-project/.cursor/rules/reforge.mdc"; then
    echo "Cursor rule still contains stale approval-workflow text" >&2
    exit 1
fi

run_workflow_installer --agent all --project-dir "$test_root/all-project" --skip-cli
test -f "$test_root/all-project/CLAUDE.md"
test -f "$test_root/all-project/GEMINI.md"
test -f "$test_root/all-project/AGENTS.md"
test -f "$test_root/all-project/CODEBUDDY.md"
test -f "$test_root/all-project/.cursor/rules/reforge.mdc"
test -f "$test_root/all-project/.claude/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-project/.dsh/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-project/.dsh/hooks/dsh-hooks.json"
test -f "$test_root/all-project/.dsh/cordis.patch.reforge.yml"
test -f "$test_root/all-project/.agents/plugins/reforge/plugin.json"
test -f "$test_root/all-project/.agents/plugins/reforge/hooks.json"
test -f "$test_root/all-project/.agents/plugins/reforge/rules/AGENTS.md"
test -f "$test_root/all-project/.agents/plugins/reforge/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-project/.opencode/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-project/.codebuddy/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-project/.agents/skills/reforge-analyze/SKILL.md"
grep -q "CLI \`$version\`," "$test_root/all-project/.agents/skills/reforge-analyze/SKILL.md"
grep -q 'report schema `28`' "$test_root/all-project/.agents/skills/reforge-analyze/SKILL.md"
run_workflow_installer --agent all --project-dir "$test_root/all-project" --force --skip-cli

# Global --agent all consistency
all_global_home="$test_root/all-global-home"
mkdir -p "$all_global_home"
HOME="$all_global_home" \
CODEX_HOME="$test_root/all-global-codex" \
CLAUDE_HOME="$test_root/all-global-claude" \
AGY_CONFIG_HOME="$test_root/all-global-agy" \
DSH_HOME="$test_root/all-global-dsh" \
XDG_CONFIG_HOME="$test_root/all-global-xdg" \
run_workflow_installer --agent all --root-dir "$test_root/should-not-leak" --skip-cli
test ! -e "$test_root/should-not-leak"
test -f "$test_root/all-global-codex/plugins/reforge/.codex-plugin/plugin.json"
test -f "$test_root/all-global-agy/plugins/reforge/plugin.json"
test -f "$test_root/all-global-agy/plugins/reforge/hooks.json"
test -f "$test_root/all-global-claude/CLAUDE.md"
test -f "$test_root/all-global-claude/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-global-dsh/AGENTS.md"
test -f "$test_root/all-global-dsh/cordis.patch.reforge.yml"

echo "installer tests passed"
