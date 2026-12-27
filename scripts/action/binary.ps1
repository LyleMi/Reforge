# Binary resolution, SHA-256 verification, and extraction for Windows GitHub Action.

function Download-Asset {
    param(
        [string]$Uri,
        [string]$OutFile
    )
    $parsed = $null
    if ([Uri]::TryCreate($Uri, [UriKind]::Absolute, [ref]$parsed) -and $parsed.IsFile) {
        Copy-Item -LiteralPath $parsed.LocalPath -Destination $OutFile -Force
        return
    }
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    } catch {}
    Invoke-WebRequest -UseBasicParsing -Uri $Uri -OutFile $OutFile
}

function Resolve-LocalReforgeBinary {
    param([string]$Candidate)
    if (-not (Test-Path -LiteralPath $Candidate -PathType Leaf)) {
        Fail-Action "binary-path does not exist: $Candidate"
    }
    $resolved = (Resolve-Path -LiteralPath $Candidate).Path
    $verRes = Invoke-NativeCapture -Executable $resolved -Arguments @("--version")
    if ($verRes.ExitCode -ne 0 -or $verRes.Output -notmatch '^reforge\s+') {
        Fail-Action "binary-path '$resolved' reported unexpected version: '$($verRes.Output)'"
    }
    Write-Host "Using local reforge binary: $resolved ($($verRes.Output))"
    return $resolved
}

function Resolve-ReleaseTag {
    param(
        [string]$RequestedVersion,
        [string]$Repository
    )
    $tag = $RequestedVersion
    if ($tag.ToLowerInvariant() -eq "latest") {
        if ($env:REFORGE_LATEST_VERSION) {
            $tag = $env:REFORGE_LATEST_VERSION.Trim()
        } else {
            try {
                [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
            } catch {}
            $headers = @{
                "User-Agent" = "reforge-github-action"
                "Accept"     = "application/vnd.github+json"
            }
            if ($env:GITHUB_TOKEN) {
                $headers["Authorization"] = "Bearer $($env:GITHUB_TOKEN)"
            }
            $releaseInfo = Invoke-RestMethod -Headers $headers -Uri "https://api.github.com/repos/$Repository/releases/latest"
            $tag = [string]$releaseInfo.tag_name
        }
    }
    if ($tag -notmatch '^v[0-9][0-9A-Za-z._-]*$') {
        Fail-Action "Invalid release tag '$tag' (expected format like 'v0.4.0')"
    }
    return $tag
}

function Test-ArchiveSha256 {
    param(
        [string]$ArchivePath,
        [string]$SumsPath,
        [string]$Asset
    )
    $escapedAsset = [regex]::Escape($Asset)
    $expected = ""
    foreach ($line in @(Get-Content -LiteralPath $SumsPath)) {
        if ($line -match ("^\s*([0-9a-fA-F]{64})\s+\*?" + $escapedAsset + "\s*$")) {
            $expected = $Matches[1].ToLowerInvariant()
            break
        }
    }
    if (-not $expected) {
        Fail-Action "Valid SHA-256 checksum entry missing for $Asset in SHA256SUMS"
    }
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $ArchivePath).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
        Fail-Action "SHA-256 verification failed for ${Asset}: expected $expected, got $actual"
    }
    Write-Host "Verified SHA-256 checksum for $Asset"
}

function Resolve-ReforgeBinary {
    param([hashtable]$Spec)
    if ($Spec.BinaryInput) {
        return (Resolve-LocalReforgeBinary -Candidate $Spec.BinaryInput)
    }
    if (-not [System.Environment]::Is64BitOperatingSystem) {
        Fail-Action "Windows releases currently require x86_64"
    }

    $tag = Resolve-ReleaseTag -RequestedVersion $Spec.Version -Repository $Spec.Repository
    $asset = "reforge-windows-x86_64.zip"
    $downloadBase = if ($Spec.ReleaseBaseUrl) { $Spec.ReleaseBaseUrl } else { "https://github.com/$($Spec.Repository)/releases/download" }
    $archivePath = Join-Path $Spec.WorkTmp $asset
    $sumsPath = Join-Path $Spec.WorkTmp "SHA256SUMS"

    Write-Host "Downloading $asset ($tag) from $downloadBase/$tag..."
    Download-Asset -Uri "$downloadBase/$tag/$asset" -OutFile $archivePath
    Download-Asset -Uri "$downloadBase/$tag/SHA256SUMS" -OutFile $sumsPath
    Test-ArchiveSha256 -ArchivePath $archivePath -SumsPath $sumsPath -Asset $asset

    $unpacked = Join-Path $Spec.WorkTmp "unpacked"
    Expand-Archive -LiteralPath $archivePath -DestinationPath $unpacked -Force
    $extractedBin = Join-Path $unpacked "reforge.exe"
    if (-not (Test-Path -LiteralPath $extractedBin -PathType Leaf)) {
        Fail-Action "Release archive $asset does not contain reforge.exe"
    }

    $expectedVersion = $tag.Substring(1)
    $verRes = Invoke-NativeCapture -Executable $extractedBin -Arguments @("--version")
    if ($verRes.ExitCode -ne 0 -or $verRes.Output -ne "reforge $expectedVersion") {
        Fail-Action "Downloaded binary reports '$($verRes.Output)', expected 'reforge $expectedVersion'"
    }

    $installDir = Join-Path $Spec.BaseTmp ("reforge-action-bin-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $installDir | Out-Null
    $installedBin = Join-Path $installDir "reforge.exe"
    Copy-Item -LiteralPath $extractedBin -Destination $installedBin -Force
    Write-Host "Verified $($verRes.Output) at $installedBin"
    return $installedBin
}
