#!/usr/bin/env sh
set -eu

repository=${REFORGE_REPOSITORY:-LyleMi/Reforge}
release_base=${REFORGE_RELEASE_BASE_URL:-https://github.com/$repository/releases/download}
release_base=${release_base%/}
version=""
bin_dir=${REFORGE_INSTALL_DIR:-"$HOME/.local/bin"}
agent=codex
skip_skill=0

usage() {
    printf '%s\n' "Usage: install.sh [--version TAG] [--bin-dir PATH] [--agent codex|claude|agy|dsh|all] [--skip-skill]"
}

should_send_github_token() {
    uri=$1
    case "$uri" in
        https://*) scheme=https; rest=${uri#https://} ;;
        http://*) scheme=http; rest=${uri#http://} ;;
        *) return 1 ;;
    esac
    authority=${rest%%/*}
    authority=${authority%%\?*}
    authority=${authority%%#*}
    case "$authority" in
        *@*) return 1 ;;
        \[::1\]|\[::1\]:*) return 0 ;;
    esac
    host=$(printf '%s' "${authority%%:*}" | tr '[:upper:]' '[:lower:]')
    case "$host" in
        github.com)
            [ "$scheme" = https ]
            return $?
            ;;
        localhost|127.0.0.1)
            return 0
            ;;
        *)
            return 1
            ;;
    esac
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --version)
            [ "$#" -ge 2 ] || { printf '%s\n' "error: --version requires a tag" >&2; exit 2; }
            version=$2
            shift 2
            ;;
        --bin-dir)
            [ "$#" -ge 2 ] || { printf '%s\n' "error: --bin-dir requires a path" >&2; exit 2; }
            bin_dir=$2
            shift 2
            ;;
        --agent)
            [ "$#" -ge 2 ] || { printf '%s\n' "error: --agent requires a name" >&2; exit 2; }
            agent=$2
            shift 2
            ;;
        --skip-skill)
            skip_skill=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            printf '%s\n' "error: unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

case "$agent" in
    codex|claude|agy|dsh|all) ;;
    *)
        printf '%s\n' "error: unsupported agent: $agent (expected codex, claude, agy, dsh, or all)" >&2
        exit 2
        ;;
esac

if ! printf '%s' "$repository" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$'; then
    printf '%s\n' "error: invalid repository slug: $repository (expected owner/repo)" >&2
    exit 1
fi

command -v curl >/dev/null 2>&1 || { printf '%s\n' "error: curl is required" >&2; exit 1; }
command -v tar >/dev/null 2>&1 || { printf '%s\n' "error: tar is required" >&2; exit 1; }

if [ -z "$version" ]; then
    if [ -n "${REFORGE_LATEST_VERSION:-}" ]; then
        version=$REFORGE_LATEST_VERSION
    else
        latest_uri=${REFORGE_LATEST_URL:-"https://github.com/$repository/releases/latest"}
        if [ -n "${GITHUB_TOKEN:-}" ] && should_send_github_token "$latest_uri"; then
            latest_url=$(curl -fsSL -H "Authorization: Bearer $GITHUB_TOKEN" -o /dev/null -w '%{url_effective}' "$latest_uri")
        else
            latest_url=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$latest_uri")
        fi
        latest_url=${latest_url%%\?*}
        latest_url=${latest_url%/}
        version=${latest_url##*/}
    fi
fi
if ! printf '%s' "$version" | grep -Eq '^v[0-9][0-9A-Za-z._-]*$'; then
    printf '%s\n' "error: invalid release tag: $version" >&2
    exit 1
fi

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
tmp_base=${TMPDIR:-/tmp}
tmp_base=${tmp_base%/}
tmp_dir=$(mktemp -d "$tmp_base/reforge-install.XXXXXX")
cleanup_stage=""
cleanup() {
    [ -z "$cleanup_stage" ] || rm -f "$cleanup_stage"
    rm -rf "$tmp_dir"
}
trap cleanup EXIT HUP INT TERM

curl -fsSL "$release_base/$version/$asset" -o "$tmp_dir/$asset"
curl -fsSL "$release_base/$version/SHA256SUMS" -o "$tmp_dir/SHA256SUMS"
expected=$(awk -v name="$asset" '$2 == name || $2 == "*" name { print $1; exit }' "$tmp_dir/SHA256SUMS" | tr '[:upper:]' '[:lower:]')
if ! printf '%s' "$expected" | grep -Eq '^[0-9a-f]{64}$'; then
    printf '%s\n' "error: valid SHA-256 checksum entry missing for $asset" >&2
    exit 1
fi
if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp_dir/$asset" | awk '{print $1}' | tr '[:upper:]' '[:lower:]')
elif command -v shasum >/dev/null 2>&1; then
    actual=$(shasum -a 256 "$tmp_dir/$asset" | awk '{print $1}' | tr '[:upper:]' '[:lower:]')
else
    printf '%s\n' "error: sha256sum or shasum is required to verify release checksums" >&2
    exit 1
fi
[ "$actual" = "$expected" ] || { printf '%s\n' "error: SHA-256 verification failed for $asset" >&2; exit 1; }

mkdir "$tmp_dir/unpacked"
tar -xzf "$tmp_dir/$asset" -C "$tmp_dir/unpacked"
extracted_bin="$tmp_dir/unpacked/reforge"
if [ ! -f "$extracted_bin" ] || [ -L "$extracted_bin" ]; then
    printf '%s\n' "error: release archive does not contain a regular reforge binary" >&2
    exit 1
fi
chmod +x "$extracted_bin"
expected_version=${version#v}
actual_version=$("$extracted_bin" --version)
[ "$actual_version" = "reforge $expected_version" ] || {
    printf '%s\n' "error: downloaded binary reports '$actual_version', expected 'reforge $expected_version'" >&2
    exit 1
}

install_atomic_file() {
    src=$1
    dst=$2
    mode=${3:-}
    dir=$(dirname "$dst")
    mkdir -p "$dir"
    stage=$(mktemp "$dir/.$(basename "$dst").XXXXXX")
    cleanup_stage="$stage"
    cp "$src" "$stage"
    [ -z "$mode" ] || chmod "$mode" "$stage"
    mv -f "$stage" "$dst"
    cleanup_stage=""
}

install_skill_for_agent() {
    target_agent=$1
    skill_source=$2
    case "$target_agent" in
        codex)
            agent_root=${CODEX_HOME:-"$HOME/.codex"}
            ;;
        claude)
            agent_root=${CLAUDE_HOME:-"$HOME/.claude"}
            ;;
        agy)
            agent_root=${AGY_CONFIG_HOME:-"$HOME/.gemini/config"}
            ;;
        dsh)
            agent_root=${DSH_HOME:-"$HOME/.dsh"}
            ;;
    esac
    skill_root="$agent_root/skills/reforge-analyze"
    install_atomic_file "$skill_source/SKILL.md" "$skill_root/SKILL.md"
    if [ "$target_agent" = codex ] && [ -d "$skill_source/agents" ]; then
        for source in "$skill_source"/agents/*; do
            [ -f "$source" ] || continue
            install_atomic_file "$source" "$skill_root/agents/${source##*/}"
        done
    fi
}

install_atomic_file "$extracted_bin" "$bin_dir/reforge" +x

if [ "$skip_skill" -eq 0 ]; then
    skill_source="$tmp_dir/unpacked/skills/reforge-analyze"
    [ -f "$skill_source/SKILL.md" ] || { printf '%s\n' "error: release archive does not contain reforge-analyze" >&2; exit 1; }
    if [ "$agent" = all ]; then
        for target_agent in codex claude agy dsh; do
            install_skill_for_agent "$target_agent" "$skill_source"
        done
    else
        install_skill_for_agent "$agent" "$skill_source"
    fi
fi

printf '%s\n' "Installed reforge $expected_version to $bin_dir/reforge"
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *)
        printf '%s\n' "$bin_dir is not on PATH. Add this line to your shell profile:"
        printf '%s\n' "export PATH=\"$bin_dir:\$PATH\""
        ;;
esac
