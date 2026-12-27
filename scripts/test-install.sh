#!/usr/bin/env sh
set -eu

repo_root=$(CDPATH= cd "$(dirname "$0")/.." && pwd -P)
version=$(awk '
    $0 == "[workspace.package]" { in_package = 1; next }
    /^\[/ && in_package { in_package = 0 }
    in_package && $1 == "version" { gsub(/"/, "", $3); print $3; exit }
' "$repo_root/Cargo.toml")
test -n "$version"
release_tag="v$version"

case "$(uname -s)" in
    Linux) platform=linux ;;
    Darwin) platform=macos ;;
    *) printf '%s\n' "error: unsupported operating system: $(uname -s)" >&2; exit 1 ;;
esac
case "$(uname -m)" in
    x86_64|amd64) architecture=x86_64 ;;
    arm64|aarch64) architecture=aarch64 ;;
    *) printf '%s\n' "error: unsupported CPU architecture: $(uname -m)" >&2; exit 1 ;;
esac
asset="reforge-$platform-$architecture.tar.gz"

compute_sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        printf '%s\n' 'error: sha256sum or shasum is required' >&2
        exit 1
    fi
}

tmp_base=${TMPDIR:-/tmp}
tmp_base=${tmp_base%/}
test_root=$(mktemp -d "$tmp_base/reforge-installer-test.XXXXXX")
trap 'rm -rf "$test_root"' EXIT HUP INT TERM
release_dir="$test_root/releases/$release_tag"
package_dir="$test_root/package"
mkdir -p "$release_dir" "$package_dir/skills/reforge-analyze/agents"

printf '%s\n' '#!/usr/bin/env sh' "printf '%s\\n' 'reforge $version'" > "$package_dir/reforge"
chmod +x "$package_dir/reforge"
printf '%s\n' 'installer fixture skill' > "$package_dir/skills/reforge-analyze/SKILL.md"
printf '%s\n' 'installer fixture agent' > "$package_dir/skills/reforge-analyze/agents/openai.yaml"
tar -czf "$release_dir/$asset" -C "$package_dir" .
checksum=$(compute_sha256 "$release_dir/$asset")
printf '%s  %s\n' "$checksum" "$asset" > "$release_dir/SHA256SUMS"

export REFORGE_RELEASE_BASE_URL="file://$test_root/releases"
export REFORGE_LATEST_VERSION="$release_tag"
export CODEX_HOME="$test_root/codex"
export CLAUDE_HOME="$test_root/claude"
export AGY_CONFIG_HOME="$test_root/agy"
export DSH_HOME="$test_root/dsh"
export PATH="$test_root/bin:$PATH"

"$repo_root/scripts/install.sh" --bin-dir "$test_root/bin"
test "$("$test_root/bin/reforge" --version)" = "reforge $version"
test -f "$test_root/codex/skills/reforge-analyze/SKILL.md"
test -f "$test_root/codex/skills/reforge-analyze/agents/openai.yaml"

# Uppercase SHA-256 digest should be normalized and accepted
upper_checksum=$(printf '%s' "$checksum" | tr '[:lower:]' '[:upper:]')
printf '%s  %s\n' "$upper_checksum" "$asset" > "$release_dir/SHA256SUMS"
"$repo_root/scripts/install.sh" --version "$release_tag" --bin-dir "$test_root/upper-bin" --skip-skill
test "$("$test_root/upper-bin/reforge" --version)" = "reforge $version"
printf '%s  %s\n' "$checksum" "$asset" > "$release_dir/SHA256SUMS"

"$repo_root/scripts/install.sh" --version "$release_tag" --bin-dir "$test_root/bin" --agent claude
test -f "$test_root/claude/skills/reforge-analyze/SKILL.md"
test ! -e "$test_root/claude/skills/reforge-analyze/agents/openai.yaml"

"$repo_root/scripts/install.sh" --version "$release_tag" --bin-dir "$test_root/bin" --agent agy
test -f "$test_root/agy/skills/reforge-analyze/SKILL.md"

# Default Antigravity global skill path when AGY_CONFIG_HOME is unset (~/.gemini/config)
agy_default_home="$test_root/agy-default-home"
mkdir -p "$agy_default_home"
env -u AGY_CONFIG_HOME HOME="$agy_default_home" \
    "$repo_root/scripts/install.sh" --version "$release_tag" --bin-dir "$test_root/agy-default-bin" --agent agy
test -f "$agy_default_home/.gemini/config/skills/reforge-analyze/SKILL.md"

"$repo_root/scripts/install.sh" --version "$release_tag" --bin-dir "$test_root/bin" --agent dsh
test -f "$test_root/dsh/skills/reforge-analyze/SKILL.md"

CODEX_HOME="$test_root/all-codex" \
CLAUDE_HOME="$test_root/all-claude" \
AGY_CONFIG_HOME="$test_root/all-agy" \
DSH_HOME="$test_root/all-dsh" \
"$repo_root/scripts/install.sh" --version "$release_tag" --bin-dir "$test_root/all-bin" --agent all
test -f "$test_root/all-codex/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-claude/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-agy/skills/reforge-analyze/SKILL.md"
test -f "$test_root/all-dsh/skills/reforge-analyze/SKILL.md"

skip_root="$test_root/skip-codex"
CODEX_HOME="$skip_root" "$repo_root/scripts/install.sh" --bin-dir "$test_root/skip-bin" --skip-skill
test ! -e "$skip_root/skills/reforge-analyze/SKILL.md"

# Verify GITHUB_TOKEN host restriction in install.sh (github.com HTTPS and loopback only)
token_check_script="$test_root/check-token-host.sh"
sed -n '/^should_send_github_token()/,/^}/p' "$repo_root/scripts/install.sh" > "$token_check_script"
sh -c "
    . '$token_check_script'
    should_send_github_token 'https://github.com/LyleMi/Reforge/releases/latest'
    should_send_github_token 'http://127.0.0.1:8080/releases/latest'
    should_send_github_token 'http://localhost:8080/releases/latest'
    should_send_github_token 'http://[::1]:8080/releases/latest'
    ! should_send_github_token 'http://github.com/LyleMi/Reforge/releases/latest'
    ! should_send_github_token 'https://evil.example.com/releases/latest'
    ! should_send_github_token 'https://github.com@evil.example.com/releases/latest'
"

if "$repo_root/scripts/install.sh" --bin-dir "$test_root/bad-agent-bin" --agent bogus >/dev/null 2>&1; then
    printf '%s\n' 'unsupported --agent unexpectedly succeeded' >&2
    exit 1
fi

# Malformed non-64-hex checksum must be rejected
printf '%s  %s\n' 'not-a-valid-sha256-digest' "$asset" > "$release_dir/SHA256SUMS"
if "$repo_root/scripts/install.sh" --bin-dir "$test_root/malformed-bin" >/dev/null 2>&1; then
    printf '%s\n' 'malformed checksum unexpectedly succeeded' >&2
    exit 1
fi

# Tampered checksum must be rejected
printf '%s  %s\n' '0000000000000000000000000000000000000000000000000000000000000000' "$asset" > "$release_dir/SHA256SUMS"
if "$repo_root/scripts/install.sh" --bin-dir "$test_root/tampered-bin" >/dev/null 2>&1; then
    printf '%s\n' 'tampered checksum unexpectedly succeeded' >&2
    exit 1
fi

# Symlinked binary in archive must be rejected
symlink_pkg="$test_root/symlink-pkg"
mkdir -p "$symlink_pkg"
ln -s "$package_dir/reforge" "$symlink_pkg/reforge"
tar -czf "$release_dir/$asset" -C "$symlink_pkg" .
symlink_checksum=$(compute_sha256 "$release_dir/$asset")
printf '%s  %s\n' "$symlink_checksum" "$asset" > "$release_dir/SHA256SUMS"
if "$repo_root/scripts/install.sh" --bin-dir "$test_root/symlink-bin" --skip-skill >/dev/null 2>&1; then
    printf '%s\n' 'symlinked binary unexpectedly succeeded' >&2
    exit 1
fi

printf '%s\n' 'installer tests passed'
