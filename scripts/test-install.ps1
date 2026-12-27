$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$metadata = cargo metadata --manifest-path (Join-Path $repoRoot "Cargo.toml") --locked --no-deps --format-version 1 | ConvertFrom-Json
$version = ($metadata.packages | Where-Object name -eq "reforge-cli").version
$releaseTag = "v$version"
$testRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("reforge-installer-test-" + [guid]::NewGuid().ToString("N"))
$releaseDir = Join-Path $testRoot "releases\$releaseTag"
$packageDir = Join-Path $testRoot "package"
$server = $null
$savedEnv = @{
    CODEX_HOME = $env:CODEX_HOME
    CLAUDE_HOME = $env:CLAUDE_HOME
    AGY_CONFIG_HOME = $env:AGY_CONFIG_HOME
    DSH_HOME = $env:DSH_HOME
    NO_PROXY = $env:NO_PROXY
}
try {
    $env:NO_PROXY = "127.0.0.1,localhost"
    New-Item -ItemType Directory -Force $releaseDir, (Join-Path $packageDir "skills\reforge-analyze\agents") | Out-Null
    Copy-Item (Join-Path $repoRoot "target\debug\reforge.exe") (Join-Path $packageDir "reforge.exe")
    Set-Content (Join-Path $packageDir "skills\reforge-analyze\SKILL.md") "installer fixture skill"
    Set-Content (Join-Path $packageDir "skills\reforge-analyze\agents\openai.yaml") "installer fixture agent"
    $asset = Join-Path $releaseDir "reforge-windows-x86_64.zip"
    Compress-Archive -Path (Join-Path $packageDir "*") -DestinationPath $asset
    $checksum = (Get-FileHash -Algorithm SHA256 $asset).Hash.ToLowerInvariant()
    Set-Content (Join-Path $releaseDir "SHA256SUMS") "$checksum  reforge-windows-x86_64.zip"

    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
    $listener.Stop()

    $python = Get-Command python -ErrorAction SilentlyContinue
    if (-not $python) { throw "Python is required to serve release fixtures for the installer test" }
    $serverOut = Join-Path $testRoot "http-server.out.log"
    $serverErr = Join-Path $testRoot "http-server.err.log"
    $server = Start-Process $python.Source -ArgumentList "-m", "http.server", "$port", "--bind", "127.0.0.1", "--directory", $testRoot -PassThru -WindowStyle Hidden -RedirectStandardOutput $serverOut -RedirectStandardError $serverErr

    $deadline = (Get-Date).AddSeconds(30)
    while ($true) {
        if ($server.HasExited) {
            throw "Release fixture server exited with code $($server.ExitCode). stderr: $(Get-Content $serverErr -Raw -ErrorAction SilentlyContinue)"
        }
        $ready = $false
        $probe = [System.Net.Sockets.TcpClient]::new()
        try {
            $ready = $probe.ConnectAsync("127.0.0.1", $port).Wait(250) -and $probe.Connected
        } catch {
            $ready = $false
        } finally {
            $probe.Dispose()
        }
        if ($ready) { break }
        if ((Get-Date) -ge $deadline) {
            throw "Release fixture server did not accept connections on 127.0.0.1:$port within 30s. stderr: $(Get-Content $serverErr -Raw -ErrorAction SilentlyContinue)"
        }
        Start-Sleep -Milliseconds 100
    }

    $env:REFORGE_RELEASE_BASE_URL = "http://127.0.0.1:$port/releases"
    $env:REFORGE_LATEST_VERSION = $releaseTag
    $env:CODEX_HOME = Join-Path $testRoot "codex"
    $env:CLAUDE_HOME = Join-Path $testRoot "claude"
    $env:AGY_CONFIG_HOME = Join-Path $testRoot "agy"
    $env:DSH_HOME = Join-Path $testRoot "dsh"
    $binDir = Join-Path $testRoot "bin"

    & (Join-Path $repoRoot "scripts\install.ps1") -BinDir $binDir
    if ((& (Join-Path $binDir "reforge.exe") --version) -ne "reforge $version") { throw "installed binary version mismatch" }
    if (-not (Test-Path (Join-Path $env:CODEX_HOME "skills\reforge-analyze\SKILL.md"))) { throw "codex skill was not installed" }
    if (-not (Test-Path (Join-Path $env:CODEX_HOME "skills\reforge-analyze\agents\openai.yaml"))) { throw "codex openai.yaml was not installed" }

    & (Join-Path $repoRoot "scripts\install.ps1") -Version $releaseTag -BinDir $binDir -Agent claude
    if (-not (Test-Path (Join-Path $env:CLAUDE_HOME "skills\reforge-analyze\SKILL.md"))) { throw "claude skill was not installed" }
    if (Test-Path (Join-Path $env:CLAUDE_HOME "skills\reforge-analyze\agents\openai.yaml")) { throw "claude install should not copy openai.yaml" }

    & (Join-Path $repoRoot "scripts\install.ps1") -Version $releaseTag -BinDir $binDir -Agent agy
    if (-not (Test-Path (Join-Path $env:AGY_CONFIG_HOME "skills\reforge-analyze\SKILL.md"))) { throw "agy skill was not installed" }

    & (Join-Path $repoRoot "scripts\install.ps1") -Version $releaseTag -BinDir $binDir -Agent dsh
    if (-not (Test-Path (Join-Path $env:DSH_HOME "skills\reforge-analyze\SKILL.md"))) { throw "dsh skill was not installed" }

    $env:CODEX_HOME = Join-Path $testRoot "all-codex"
    $env:CLAUDE_HOME = Join-Path $testRoot "all-claude"
    $env:AGY_CONFIG_HOME = Join-Path $testRoot "all-agy"
    $env:DSH_HOME = Join-Path $testRoot "all-dsh"
    & (Join-Path $repoRoot "scripts\install.ps1") -Version $releaseTag -BinDir (Join-Path $testRoot "all-bin") -Agent all
    foreach ($root in @($env:CODEX_HOME, $env:CLAUDE_HOME, $env:AGY_CONFIG_HOME, $env:DSH_HOME)) {
        if (-not (Test-Path (Join-Path $root "skills\reforge-analyze\SKILL.md"))) { throw "all install missed $root" }
    }

    $skipRoot = Join-Path $testRoot "skip-codex"
    $env:CODEX_HOME = $skipRoot
    & (Join-Path $repoRoot "scripts\install.ps1") -BinDir (Join-Path $testRoot "skip-bin") -SkipSkill
    if (Test-Path (Join-Path $skipRoot "skills\reforge-analyze\SKILL.md")) { throw "-SkipSkill installed a skill" }

    Set-Content (Join-Path $releaseDir "SHA256SUMS") (('0' * 64) + "  reforge-windows-x86_64.zip")
    $failed = $false
    try {
        & (Join-Path $repoRoot "scripts\install.ps1") -BinDir (Join-Path $testRoot "tampered-bin")
    } catch {
        $failed = $_.Exception.Message -match "SHA-256 verification failed"
    }
    if (-not $failed) { throw "tampered checksum unexpectedly succeeded" }
    Write-Output "installer tests passed"
} finally {
    if ($server -and -not $server.HasExited) {
        Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue
        try { $server.WaitForExit(5000) | Out-Null } catch {}
    }
    Remove-Item Env:REFORGE_RELEASE_BASE_URL -ErrorAction SilentlyContinue
    Remove-Item Env:REFORGE_LATEST_VERSION -ErrorAction SilentlyContinue
    foreach ($key in $savedEnv.Keys) {
        if ($null -eq $savedEnv[$key]) {
            Remove-Item "Env:$key" -ErrorAction SilentlyContinue
        } else {
            Set-Item "Env:$key" $savedEnv[$key]
        }
    }
    if (Test-Path $testRoot) { Remove-Item -Recurse -Force $testRoot -ErrorAction SilentlyContinue }
}
