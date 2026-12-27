[CmdletBinding()]
param(
    [string]$Version,
    [string]$BinDir,
    [ValidateSet("codex", "claude", "agy", "dsh", "all")][string]$Agent = "codex",
    [switch]$SkipSkill
)

$ErrorActionPreference = "Stop"

try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {}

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

function Resolve-LatestReleaseTag {
    param([string]$Uri)
    $headers = @{ "User-Agent" = "reforge-installer" }
    if ($env:GITHUB_TOKEN -and $env:GITHUB_TOKEN.Trim()) {
        $parsedTarget = $null
        if ([Uri]::TryCreate($Uri, [UriKind]::Absolute, [ref]$parsedTarget) `
            -and [string]::IsNullOrEmpty($parsedTarget.UserInfo) `
            -and (($parsedTarget.Scheme -eq "https" -and $parsedTarget.Host -eq "github.com") -or $parsedTarget.IsLoopback)) {
            $headers["Authorization"] = "Bearer $($env:GITHUB_TOKEN.Trim())"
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
        throw "Failed to resolve latest release tag from $Uri"
    }
    $parsedFinal = $null
    if ([Uri]::TryCreate($finalUri, [UriKind]::Absolute, [ref]$parsedFinal)) {
        $segments = $parsedFinal.AbsolutePath.TrimEnd('/') -split '/'
        return [string]$segments[-1]
    }
    return [string](($finalUri.TrimEnd('/') -split '/')[-1])
}

$repository = if ($env:REFORGE_REPOSITORY) { $env:REFORGE_REPOSITORY.Trim() } else { "LyleMi/Reforge" }
if ($repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$') {
    throw "Invalid repository slug: $repository (expected owner/repo)"
}
$releaseBase = if ($env:REFORGE_RELEASE_BASE_URL) { $env:REFORGE_RELEASE_BASE_URL.Trim().TrimEnd('/') } else { "https://github.com/$repository/releases/download" }
if (-not $BinDir) {
    $BinDir = if ($env:REFORGE_INSTALL_DIR) { $env:REFORGE_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "Reforge\bin" }
}
if (-not $Version) {
    if ($env:REFORGE_LATEST_VERSION) {
        $Version = $env:REFORGE_LATEST_VERSION.Trim()
    } else {
        $latestUri = if ($env:REFORGE_LATEST_URL) { $env:REFORGE_LATEST_URL.Trim() } else { "https://github.com/$repository/releases/latest" }
        $Version = Resolve-LatestReleaseTag -Uri $latestUri
    }
}
if ($Version -notmatch '^v[0-9][0-9A-Za-z._-]*$') { throw "Invalid release tag: $Version" }

$windowsArch = Get-WindowsArchitecture
if ($windowsArch -ne "x86_64") {
    throw "Windows releases currently support x86_64 only (detected: $windowsArch)"
}
$asset = "reforge-windows-x86_64.zip"
$tempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("reforge-install-" + [System.IO.Path]::GetRandomFileName())
New-Item -ItemType Directory -Path $tempRoot | Out-Null
try {
    $archive = Join-Path $tempRoot $asset
    $sums = Join-Path $tempRoot "SHA256SUMS"
    Invoke-WebRequest -UseBasicParsing -Uri "$releaseBase/$Version/$asset" -OutFile $archive
    Invoke-WebRequest -UseBasicParsing -Uri "$releaseBase/$Version/SHA256SUMS" -OutFile $sums

    $escapedAsset = [regex]::Escape($asset)
    $expected = ""
    foreach ($line in @(Get-Content -LiteralPath $sums)) {
        if ($line -match ("^\s*([0-9a-fA-F]{64})\s+\*?" + $escapedAsset + "\s*$")) {
            $expected = $Matches[1].ToLowerInvariant()
            break
        }
    }
    if (-not $expected) { throw "Valid SHA-256 checksum entry missing for $asset" }
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash.ToLowerInvariant()
    if ($actual -ne $expected) { throw "SHA-256 verification failed for $asset" }

    $unpacked = Join-Path $tempRoot "unpacked"
    Expand-Archive -LiteralPath $archive -DestinationPath $unpacked
    $binary = Join-Path $unpacked "reforge.exe"
    if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) { throw "Release archive does not contain reforge.exe" }
    $binaryItem = Get-Item -LiteralPath $binary -Force
    if (($binaryItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Release archive contains a reparse point/symlink instead of a regular reforge.exe binary"
    }

    $expectedVersion = $Version.Substring(1)
    $actualVersion = (& $binary --version | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $actualVersion -ne "reforge $expectedVersion") {
        throw "Downloaded binary reports '$actualVersion', expected 'reforge $expectedVersion'"
    }

    function Install-FileAtomic($Source, $Destination) {
        $dir = Split-Path -Parent $Destination
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $stage = Join-Path $dir ("." + (Split-Path -Leaf $Destination) + "." + [System.IO.Path]::GetRandomFileName() + ".tmp")
        try {
            Copy-Item -LiteralPath $Source -Destination $stage
            Move-Item -Force -LiteralPath $stage -Destination $Destination
        } finally {
            if (Test-Path -LiteralPath $stage) {
                Remove-Item -LiteralPath $stage -Force -ErrorAction SilentlyContinue
            }
        }
    }

    function Install-SkillForAgent([string]$TargetAgent, [string]$SkillSource) {
        $agentRoot = switch ($TargetAgent) {
            "codex" { if ($env:CODEX_HOME) { $env:CODEX_HOME } else { Join-Path $HOME ".codex" } }
            "claude" { if ($env:CLAUDE_HOME) { $env:CLAUDE_HOME } else { Join-Path $HOME ".claude" } }
            "agy" { if ($env:AGY_CONFIG_HOME) { $env:AGY_CONFIG_HOME } else { Join-Path $HOME ".gemini\config" } }
            "dsh" { if ($env:DSH_HOME) { $env:DSH_HOME } else { Join-Path $HOME ".dsh" } }
        }
        $skillRoot = Join-Path $agentRoot "skills\reforge-analyze"
        Install-FileAtomic (Join-Path $SkillSource "SKILL.md") (Join-Path $skillRoot "SKILL.md")
        if ($TargetAgent -eq "codex") {
            $agents = Join-Path $SkillSource "agents"
            if (Test-Path -LiteralPath $agents -PathType Container) {
                Get-ChildItem -LiteralPath $agents -File | ForEach-Object {
                    Install-FileAtomic $_.FullName (Join-Path $skillRoot "agents\$($_.Name)")
                }
            }
        }
    }

    Install-FileAtomic $binary (Join-Path $BinDir "reforge.exe")

    if (-not $SkipSkill) {
        $skillSource = Join-Path $unpacked "skills\reforge-analyze"
        if (-not (Test-Path -LiteralPath (Join-Path $skillSource "SKILL.md") -PathType Leaf)) { throw "Release archive does not contain reforge-analyze" }
        $targets = if ($Agent -eq "all") { @("codex", "claude", "agy", "dsh") } else { @($Agent) }
        foreach ($targetAgent in $targets) {
            Install-SkillForAgent $targetAgent $skillSource
        }
    }

    Write-Output "Installed reforge $expectedVersion to $(Join-Path $BinDir 'reforge.exe')"
    $pathEntries = $env:PATH -split [IO.Path]::PathSeparator
    if ($pathEntries -notcontains $BinDir) {
        Write-Output "$BinDir is not on PATH. Add it for your user account with:"
        Write-Output ('[Environment]::SetEnvironmentVariable("Path", "{0};" + [Environment]::GetEnvironmentVariable("Path", "User"), "User")' -f $BinDir)
    }
} finally {
    if (Test-Path -LiteralPath $tempRoot) { Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue }
}
