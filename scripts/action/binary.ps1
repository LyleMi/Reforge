# Binary resolution, SHA-256 verification, and extraction for Windows GitHub Action.

function Enable-Tls12 {
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    } catch {}
}

function Get-WindowsArchitecture {
    $candidates = New-Object System.Collections.Generic.List[string]
    if ($env:PROCESSOR_ARCHITEW6432 -and $env:PROCESSOR_ARCHITEW6432.Trim()) {
        [void]$candidates.Add($env:PROCESSOR_ARCHITEW6432.Trim().ToUpperInvariant())
    }
    try {
        $osArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
        if ($null -ne $osArch) {
            [void]$candidates.Add(([string]$osArch).ToUpperInvariant())
        }
    } catch {}
    if ($env:PROCESSOR_ARCHITECTURE -and $env:PROCESSOR_ARCHITECTURE.Trim()) {
        [void]$candidates.Add($env:PROCESSOR_ARCHITECTURE.Trim().ToUpperInvariant())
    }

    foreach ($candidate in $candidates) {
        switch ($candidate) {
            "ARM64"   { return "arm64" }
            "AARCH64" { return "arm64" }
            "X64"     { return "x86_64" }
            "AMD64"   { return "x86_64" }
            "X86_64"  { return "x86_64" }
            "X86"     { return "x86" }
            "ARM"     { return "arm" }
        }
    }
    if ([System.Environment]::Is64BitOperatingSystem) { return "x86_64" }
    return "x86"
}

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
    Enable-Tls12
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

function Resolve-RedirectReleaseTag {
    param(
        [string]$Uri,
        [string]$Token = ""
    )
    Enable-Tls12
    $headers = @{ "User-Agent" = "reforge-github-action" }
    if ($Token) {
        $parsedTarget = $null
        if ([Uri]::TryCreate($Uri, [UriKind]::Absolute, [ref]$parsedTarget) `
            -and [string]::IsNullOrEmpty($parsedTarget.UserInfo) `
            -and (($parsedTarget.Scheme -eq "https" -and $parsedTarget.Host -eq "github.com") -or $parsedTarget.IsLoopback)) {
            $headers["Authorization"] = "Bearer $Token"
        }
    }

    $resp = $null
    try {
        $resp = Invoke-WebRequest -UseBasicParsing -Method Head -Headers $headers -Uri $Uri
    } catch {
        $resp = Invoke-WebRequest -UseBasicParsing -Headers $headers -Uri $Uri
    }

    $finalUri = ""
    if ($null -ne $resp -and $null -ne $resp.BaseResponse) {
        if ($resp.BaseResponse.PSObject.Properties["ResponseUri"] -and $resp.BaseResponse.ResponseUri) {
            $finalUri = [string]$resp.BaseResponse.ResponseUri.AbsoluteUri
        } elseif ($resp.BaseResponse.PSObject.Properties["RequestMessage"] -and $resp.BaseResponse.RequestMessage -and $resp.BaseResponse.RequestMessage.RequestUri) {
            $finalUri = [string]$resp.BaseResponse.RequestMessage.RequestUri.AbsoluteUri
        }
    }
    if (-not $finalUri -and $null -ne $resp -and $null -ne $resp.Headers -and $resp.Headers["Location"]) {
        $finalUri = [string]$resp.Headers["Location"]
    }
    if (-not $finalUri) {
        return ""
    }
    $parsedFinal = $null
    if ([Uri]::TryCreate($finalUri, [UriKind]::Absolute, [ref]$parsedFinal)) {
        $segments = $parsedFinal.AbsolutePath.TrimEnd('/') -split '/'
        return [string]$segments[-1]
    }
    return [string](($finalUri.TrimEnd('/') -split '/')[-1])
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
            $latestUri = if ($env:REFORGE_LATEST_URL) { $env:REFORGE_LATEST_URL.Trim() } else { "https://github.com/$Repository/releases/latest" }
            $token = if ($env:GITHUB_TOKEN) { $env:GITHUB_TOKEN.Trim() } else { "" }
            $tag = Resolve-RedirectReleaseTag -Uri $latestUri -Token $token
        }
    }
    if ($tag -notmatch '^v[0-9][0-9A-Za-z._-]*$') {
        Fail-Action "Invalid release tag '$tag' (expected format like 'v0.5.0')"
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

function Assert-RegularExtractedBinary {
    param(
        [string]$Path,
        [string]$Asset
    )
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        Fail-Action "Release archive $Asset does not contain reforge.exe"
    }
    $item = Get-Item -LiteralPath $Path -Force
    if (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
        Fail-Action "Release archive $Asset contains a reparse point/symlink instead of a regular reforge.exe binary"
    }
}

function Resolve-ReforgeBinary {
    param([hashtable]$Spec)
    if ($Spec.BinaryInput) {
        return (Resolve-LocalReforgeBinary -Candidate $Spec.BinaryInput)
    }

    $windowsArch = Get-WindowsArchitecture
    if ($windowsArch -ne "x86_64") {
        Fail-Action "Windows releases currently support x86_64 only (detected: $windowsArch)"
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
    Assert-RegularExtractedBinary -Path $extractedBin -Asset $asset

    $expectedVersion = $tag.Substring(1)
    $verRes = Invoke-NativeCapture -Executable $extractedBin -Arguments @("--version")
    if ($verRes.ExitCode -ne 0 -or $verRes.Output -ne "reforge $expectedVersion") {
        Fail-Action "Downloaded binary reports '$($verRes.Output)', expected 'reforge $expectedVersion'"
    }

    $installDir = Join-Path $Spec.BaseTmp ("reforge-action-bin-" + [System.IO.Path]::GetRandomFileName())
    New-Item -ItemType Directory -Force -Path $installDir | Out-Null
    $installedBin = Join-Path $installDir "reforge.exe"
    Copy-Item -LiteralPath $extractedBin -Destination $installedBin -Force
    Write-Host "Verified $($verRes.Output) at $installedBin"
    return $installedBin
}
