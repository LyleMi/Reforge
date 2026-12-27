#!/usr/bin/env sh
set -eu
script_dir=$(CDPATH= cd "$(dirname "$0")" && pwd -P)
repo_root=$(CDPATH= cd "$script_dir/.." && pwd -P)
workflow_installer="$script_dir/install-agent-workflow.sh"
canonical_installer="$script_dir/install-reforge.sh"
test_root=$(mktemp -d)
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
    fi
}

help_output=$(run_workflow_installer --help)
printf '%s\n' "$help_output" | grep -q '^Usage: scripts/install-agent-workflow.sh \[options\]$'
printf '%s\n' "$help_output" | grep -q -- '-h, --help'
printf '%s\n' "$help_output" | grep -q 'agy, dsh'
run_workflow_installer -h >/dev/null
"$canonical_installer" --help >/dev/null

# Validate repo manifests and hook definitions
for json_file in \
    "$repo_root/.codex-plugin/plugin.json" \
    "$repo_root/.codex-plugin/bundle.json" \
    "$repo_root/.claude-plugin/plugin.json" \
    "$repo_root/.claude-plugin/marketplace.json" \
    "$repo_root/.antigravity-plugin/plugin.json" \
    "$repo_root/hooks.json" \
    "$repo_root/hooks/hooks.json"
do
    test -f "$json_file"
    assert_valid_json "$json_file"
done
grep -q '"version": "0.4.0"' "$repo_root/.codex-plugin/plugin.json"
grep -q '"cli_version": "0.4.0"' "$repo_root/.codex-plugin/bundle.json"
grep -q '"version": "0.4.0"' "$repo_root/.claude-plugin/plugin.json"
grep -q '"version": "0.4.0"' "$repo_root/.claude-plugin/marketplace.json"
grep -q '"version": "0.4.0"' "$repo_root/.antigravity-plugin/plugin.json"
grep -q '"reforge-check"' "$repo_root/hooks.json"
grep -q 'CLAUDE_PLUGIN_ROOT' "$repo_root/hooks/hooks.json"
grep -q 'dsh-hooks-claude-code' "$repo_root/integrations/dsh/cordis.patch.yml"

run_workflow_installer --skills-only --skills-dir "$test_root/skills" --agent-dir "$test_root/agents" --skip-cli
test -f "$test_root/skills/reforge-analyze/SKILL.md"
test ! -e "$test_root/skills/reforge-plan"
test -f "$test_root/agents/reforge-investigator.toml"
grep -q 'CLI `0.4.0`,' "$test_root/skills/reforge-analyze/SKILL.md"
grep -q 'report schema `27`' "$test_root/skills/reforge-analyze/SKILL.md"
grep -q 'Require CLI 0.4.0 and' "$test_root/agents/reforge-investigator.toml"
grep -q 'artifact schema 6' "$test_root/agents/reforge-investigator.toml"
if grep -Eqi 'legacy issue envelope|schema-v3 InvestigationArtifact' "$test_root/skills/reforge-analyze/SKILL.md" "$test_root/agents/reforge-investigator.toml"; then
    echo "installed workflow contains a stale schema contract" >&2
    exit 1
fi

if run_workflow_installer --skills-only --skills-dir "$test_root/skills" --agent-dir "$test_root/agents" --skip-cli 2>/dev/null; then
    echo "update without --force unexpectedly succeeded" >&2
    exit 1
fi
run_workflow_installer --skills-only --skills-dir "$test_root/skills" --agent-dir "$test_root/agents" --skip-cli --force

run_workflow_installer --plugin --plugin-dir "$test_root/plugin" --skip-agent --skip-cli
test -f "$test_root/plugin/.codex-plugin/plugin.json"
test -f "$test_root/plugin/.codex-plugin/bundle.json"
test ! -e "$test_root/plugin/.codex/agents/reforge-investigator.toml"
grep -q '"report_schema": 27' "$test_root/plugin/.codex-plugin/bundle.json"
grep -q '"cli_version": "0.4.0"' "$test_root/plugin/.codex-plugin/bundle.json"
grep -q 'CLI `0.4.0`,' "$test_root/plugin/skills/reforge-analyze/SKILL.md"
grep -q 'report schema `27`' "$test_root/plugin/skills/reforge-analyze/SKILL.md"

run_workflow_installer --agent claude --project-dir "$test_root/claude-project" --skip-cli
test -f "$test_root/claude-project/CLAUDE.md"
test -f "$test_root/claude-project/.claude/skills/reforge-analyze/SKILL.md"

run_workflow_installer --agent claude --plugin-dir "$test_root/claude-plugin" --skip-cli
test -f "$test_root/claude-plugin/.claude-plugin/plugin.json"
test -f "$test_root/claude-plugin/hooks/hooks.json"
test -f "$test_root/claude-plugin/hooks/reforge-claude-stop.sh"
test -f "$test_root/claude-plugin/skills/reforge-analyze/SKILL.md"
assert_valid_json "$test_root/claude-plugin/.claude-plugin/plugin.json"
assert_valid_json "$test_root/claude-plugin/hooks/hooks.json"

run_workflow_installer --agent agy --root-dir "$test_root/agy-global" --skip-cli
test -f "$test_root/agy-global/plugins/reforge/plugin.json"
test -f "$test_root/agy-global/plugins/reforge/hooks.json"
test -f "$test_root/agy-global/plugins/reforge/hooks/reforge-agy-stop.sh"
test -f "$test_root/agy-global/plugins/reforge/rules/AGENTS.md"
test -f "$test_root/agy-global/plugins/reforge/skills/reforge-analyze/SKILL.md"
test ! -e "$test_root/agy-global/plugins/reforge/skills/reforge-plan"
assert_valid_json "$test_root/agy-global/plugins/reforge/plugin.json"
assert_valid_json "$test_root/agy-global/plugins/reforge/hooks.json"

run_workflow_installer --agent agy --root-dir "$test_root/agy-global-guard" --with-guard --skip-cli
test -f "$test_root/agy-global-guard/plugins/reforge/skills/reforge-plan/SKILL.md"
test -f "$test_root/agy-global-guard/plugins/reforge/skills/reforge-apply/SKILL.md"
test -f "$test_root/agy-global-guard/plugins/reforge/skills/reforge-verify/SKILL.md"

run_workflow_installer --agent agy --skills-only --root-dir "$test_root/agy-skills-only" --skip-cli
test -f "$test_root/agy-skills-only/skills/reforge-analyze/SKILL.md"
test ! -e "$test_root/agy-skills-only/plugins"

run_workflow_installer --agent agy --project-dir "$test_root/agy-project" --skip-cli
test -f "$test_root/agy-project/.agents/plugins/reforge/plugin.json"
test -f "$test_root/agy-project/.agents/plugins/reforge/hooks.json"
test -f "$test_root/agy-project/.agents/plugins/reforge/hooks/reforge-agy-stop.sh"
test -f "$test_root/agy-project/.agents/plugins/reforge/rules/AGENTS.md"
test -f "$test_root/agy-project/.agents/plugins/reforge/skills/reforge-analyze/SKILL.md"

run_workflow_installer --agent agy --skills-only --project-dir "$test_root/agy-project-skills" --skip-cli
test -f "$test_root/agy-project-skills/AGENTS.md"
test -f "$test_root/agy-project-skills/.agents/skills/reforge-analyze/SKILL.md"
test ! -e "$test_root/agy-project-skills/.agents/plugins"

mkdir -p "$test_root/dsh-global"
printf '%s\n' '# existing user patch' > "$test_root/dsh-global/cordis.patch.yml"
run_workflow_installer --agent dsh --root-dir "$test_root/dsh-global" --skip-cli
test -f "$test_root/dsh-global/AGENTS.md"
test -f "$test_root/dsh-global/skills/reforge-analyze/SKILL.md"
test -f "$test_root/dsh-global/cordis.patch.reforge.yml"
grep -q '# existing user patch' "$test_root/dsh-global/cordis.patch.yml"

mkdir -p "$test_root/dsh-project/.dsh"
printf '%s\n' '# existing project patch' > "$test_root/dsh-project/.dsh/cordis.patch.yml"
run_workflow_installer --agent dsh --project-dir "$test_root/dsh-project" --skip-cli
test -f "$test_root/dsh-project/AGENTS.md"
test -f "$test_root/dsh-project/.dsh/skills/reforge-analyze/SKILL.md"
test -f "$test_root/dsh-project/.dsh/cordis.patch.reforge.yml"
grep -q '# existing project patch' "$test_root/dsh-project/.dsh/cordis.patch.yml"

run_workflow_installer --agent gemini --project-dir "$test_root/gemini-project" --skip-cli
test -f "$test_root/gemini-project/GEMINI.md"

run_workflow_installer --agent opencode --project-dir "$test_root/opencode-project" --skip-cli
test -f "$test_root/opencode-project/AGENTS.md"
test -f "$test_root/opencode-project/.opencode/skills/reforge-analyze/SKILL.md"

run_workflow_installer --agent codebuddy --project-dir "$test_root/codebuddy-project" --skip-cli
test -f "$test_root/codebuddy-project/CODEBUDDY.md"
test -f "$test_root/codebuddy-project/.codebuddy/skills/reforge-analyze/SKILL.md"

run_workflow_installer --skills-only --skills-dir "$test_root/guard-skills" --agent-dir "$test_root/guard-agents" --skip-cli --with-guard
test -f "$test_root/guard-skills/reforge-plan/SKILL.md"
test -f "$test_root/guard-skills/reforge-apply/SKILL.md"
test -f "$test_root/guard-skills/reforge-verify/SKILL.md"
grep -q 'CLI `0.4.0`,' "$test_root/guard-skills/reforge-plan/SKILL.md"
grep -q 'CLI `0.4.0`,' "$test_root/guard-skills/reforge-apply/SKILL.md"
grep -q 'CLI `0.4.0`,' "$test_root/guard-skills/reforge-verify/SKILL.md"

run_workflow_installer --agent cursor --project-dir "$test_root/cursor-project" --skip-cli
test -f "$test_root/cursor-project/.cursor/rules/reforge.mdc"

run_workflow_installer --agent all --project-dir "$test_root/all-project" --skip-cli
test -f "$test_root/all-project/CLAUDE.md"
test -f "$test_root/all-project/GEMINI.md"
test -f "$test_root/all-project/AGENTS.md"
test -f "$test_root/all-project/CODEBUDDY.md"
test -f "$test_root/all-project/.cursor/rules/reforge.mdc"
test -f "$test_root/all-project/.claude/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-project/.dsh/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-project/.dsh/cordis.patch.reforge.yml"
test -f "$test_root/all-project/.agents/plugins/reforge/plugin.json"
test -f "$test_root/all-project/.agents/plugins/reforge/hooks.json"
test -f "$test_root/all-project/.agents/plugins/reforge/hooks/reforge-agy-stop.sh"
test -f "$test_root/all-project/.agents/plugins/reforge/rules/AGENTS.md"
test -f "$test_root/all-project/.agents/plugins/reforge/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-project/.opencode/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-project/.codebuddy/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-project/.agents/skills/reforge-analyze/SKILL.md"
grep -q 'CLI `0.4.0`,' "$test_root/all-project/.agents/skills/reforge-analyze/SKILL.md"
grep -q 'report schema `27`' "$test_root/all-project/.agents/skills/reforge-analyze/SKILL.md"
run_workflow_installer --agent all --project-dir "$test_root/all-project" --force --skip-cli

for portable_agent in claude dsh gemini opencode codebuddy cursor generic; do
    portable_root="$test_root/$portable_agent-global-case"
    run_workflow_installer --agent "$portable_agent" --root-dir "$portable_root" --skip-cli
done
test -f "$test_root/claude-global-case/CLAUDE.md"
test -f "$test_root/claude-global-case/skills/reforge-analyze/SKILL.md"
test -f "$test_root/dsh-global-case/AGENTS.md"
test -f "$test_root/dsh-global-case/skills/reforge-analyze/SKILL.md"
test -f "$test_root/dsh-global-case/cordis.patch.reforge.yml"
test -f "$test_root/gemini-global-case/GEMINI.md"
test ! -e "$test_root/gemini-global-case/skills"
test -f "$test_root/opencode-global-case/AGENTS.md"
test -f "$test_root/opencode-global-case/skills/reforge-analyze/SKILL.md"
test -f "$test_root/codebuddy-global-case/CODEBUDDY.md"
test -f "$test_root/codebuddy-global-case/skills/reforge-analyze/SKILL.md"
test -f "$test_root/cursor-global-case/rules/reforge.mdc"
test ! -e "$test_root/cursor-global-case/skills"
test -f "$test_root/generic-global-case/AGENTS.md"
test -f "$test_root/generic-global-case/skills/reforge-analyze/SKILL.md"

# Smoke-test Stop hook loop guards and fail-open behavior
agy_out=$(printf '%s' '{"continuationActive":true,"terminationReason":"NO_TOOL_CALL","cwd":"/nonexistent"}' | sh "$repo_root/hooks/reforge-agy-stop.sh")
test "$agy_out" = "{}"
agy_out=$(printf '%s' '{"continuationActive":false,"terminationReason":"USER_CANCELED","cwd":"/nonexistent"}' | sh "$repo_root/hooks/reforge-agy-stop.sh")
test "$agy_out" = "{}"
agy_out=$(printf '%s' '{"continuationActive":false,"terminationReason":"NO_TOOL_CALL","cwd":"/nonexistent"}' | sh "$repo_root/hooks/reforge-agy-stop.sh")
test "$agy_out" = "{}"
claude_out=$(printf '%s' '{"stop_hook_active":true,"cwd":"/nonexistent"}' | sh "$repo_root/hooks/reforge-claude-stop.sh")
test -z "$claude_out"

echo "installer tests passed"
