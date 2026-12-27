#!/usr/bin/env bash
# Binary resolution, SHA-256 verification, and extraction for Reforge GitHub Action.

should_send_github_token() {
    local uri="$1"
    local scheme rest authority host
    case "$uri" in
        https://*) scheme="https"; rest="${uri#https://}" ;;
        http://*) scheme="http"; rest="${uri#http://}" ;;
        *) return 1 ;;
    esac
    authority="${rest%%/*}"
    authority="${authority%%\?*}"
    authority="${authority%%#*}"
    case "$authority" in
        *@*) return 1 ;;
    esac
    case "$authority" in
        \[::1\]|\[::1\]:*)
            return 0
            ;;
    esac
    host="${authority%%:*}"
    host="$(to_lower "$host")"
    case "$host" in
        github.com)
            [ "$scheme" = "https" ]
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

resolve_local_binary() {
    local candidate="$1"
    [ -f "$candidate" ] || die "binary-path does not exist: $candidate"
    [ -x "$candidate" ] || die "binary-path is not executable: $candidate"
    local actual_ver
    actual_ver="$("$candidate" --version 2>&1)" || die "Failed to run '$candidate --version': $actual_ver"
    case "$actual_ver" in
        reforge\ *) ;;
        *) die "binary-path '$candidate' reported unexpected version: '$actual_ver'" ;;
    esac
    info "Using local reforge binary: $candidate ($actual_ver)"
    reforge_bin="$(resolve_abs_path "$candidate")"
}

resolve_release_tag() {
    local tag="$1"
    if [ "$(to_lower "$tag")" = "latest" ]; then
        if [ -n "${REFORGE_LATEST_VERSION:-}" ]; then
            tag="$(trim "$REFORGE_LATEST_VERSION")"
        else
            local latest_uri latest_url
            latest_uri="${REFORGE_LATEST_URL:-https://github.com/${repository}/releases/latest}"
            if [ -n "${GITHUB_TOKEN:-}" ] && should_send_github_token "$latest_uri"; then
                latest_url="$(curl -fsSL -H "Authorization: Bearer ${GITHUB_TOKEN}" -o /dev/null -w '%{url_effective}' "$latest_uri")" \
                    || die "Failed to resolve latest release tag for ${repository}"
            else
                latest_url="$(curl -fsSL -o /dev/null -w '%{url_effective}' "$latest_uri")" \
                    || die "Failed to resolve latest release tag for ${repository}"
            fi
            latest_url="${latest_url%%\?*}"
            latest_url="${latest_url%/}"
            tag="${latest_url##*/}"
        fi
    fi
    if ! printf '%s' "$tag" | grep -Eq '^v[0-9][0-9A-Za-z._-]*$'; then
        die "Invalid release tag '$tag' (expected format like 'v0.5.0')"
    fi
    printf '%s' "$tag"
}

detect_release_asset() {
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
    printf 'reforge-%s-%s.tar.gz' "$platform" "$architecture"
}

verify_archive_sha256() {
    local archive_path="$1"
    local sums_path="$2"
    local asset="$3"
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
}

extract_and_verify_binary() {
    local archive_path="$1"
    local asset="$2"
    local tag="$3"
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

resolve_binary() {
    if [ -n "$binary_input" ]; then
        resolve_local_binary "$binary_input"
        return 0
    fi
    command -v curl >/dev/null 2>&1 || die "curl is required to download reforge release archives"
    command -v tar >/dev/null 2>&1 || die "tar is required to unpack reforge release archives"

    local tag asset download_base archive_path sums_path
    tag="$(resolve_release_tag "$version")"
    asset="$(detect_release_asset)"
    download_base="${release_base_url:-https://github.com/${repository}/releases/download}"
    archive_path="${work_tmp}/${asset}"
    sums_path="${work_tmp}/SHA256SUMS"

    info "Downloading ${asset} (${tag}) from ${download_base}/${tag}..."
    curl -fsSL "${download_base}/${tag}/${asset}" -o "$archive_path" \
        || die "Failed to download ${download_base}/${tag}/${asset}"
    curl -fsSL "${download_base}/${tag}/SHA256SUMS" -o "$sums_path" \
        || die "Failed to download ${download_base}/${tag}/SHA256SUMS"

    verify_archive_sha256 "$archive_path" "$sums_path" "$asset"
    extract_and_verify_binary "$archive_path" "$asset" "$tag"
}
