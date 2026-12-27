$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)

function Get-WorkspaceVersion([string]$CargoTomlPath) {
    $inPackage = $false
    foreach ($line in @(Get-Content -LiteralPath $CargoTomlPath)) {
        $trimmed = $line.Trim()
        if ($trimmed -eq "[workspace.package]") { $inPackage = $true; continue }
        if ($inPackage -and $trimmed.StartsWith("[")) { break }
        if ($inPackage -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    throw "Unable to read [workspace.package] version from $CargoTomlPath"
}

$version = Get-WorkspaceVersion (Join-Path $repoRoot "Cargo.toml")
$releaseTag = "v$version"
$testRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("reforge-installer-test-" + [System.IO.Path]::GetRandomFileName())
$releaseDir = Join-Path $testRoot "releases\$releaseTag"
$packageDir = Join-Path $testRoot "package"
$server = $null
$savedEnv = @{
    CODEX_HOME               = $env:CODEX_HOME
    CLAUDE_HOME              = $env:CLAUDE_HOME
    AGY_CONFIG_HOME          = $env:AGY_CONFIG_HOME
    DSH_HOME                 = $env:DSH_HOME
    NO_PROXY                 = $env:NO_PROXY
    REFORGE_RELEASE_BASE_URL = $env:REFORGE_RELEASE_BASE_URL
    REFORGE_LATEST_VERSION   = $env:REFORGE_LATEST_VERSION
    REFORGE_LATEST_URL       = $env:REFORGE_LATEST_URL
    PROCESSOR_ARCHITEW6432   = $env:PROCESSOR_ARCHITEW6432
}
try {
    $env:NO_PROXY = "127.0.0.1,localhost"
    New-Item -ItemType Directory -Force $releaseDir, (Join-Path $packageDir "skills\reforge-analyze\agents") | Out-Null
    Copy-Item (Join-Path $repoRoot "target\debug\reforge.exe") (Join-Path $packageDir "reforge.exe")
    [System.IO.File]::WriteAllText((Join-Path $packageDir "skills\reforge-analyze\SKILL.md"), "installer fixture skill`n", $utf8NoBom)
    [System.IO.File]::WriteAllText((Join-Path $packageDir "skills\reforge-analyze\agents\openai.yaml"), "installer fixture agent`n", $utf8NoBom)
    $asset = Join-Path $releaseDir "reforge-windows-x86_64.zip"
    Compress-Archive -Path (Join-Path $packageDir "*") -DestinationPath $asset
    $checksum = (Get-FileHash -Algorithm SHA256 $asset).Hash.ToLowerInvariant()
    [System.IO.File]::WriteAllText((Join-Path $releaseDir "SHA256SUMS"), "$checksum  reforge-windows-x86_64.zip`n", $utf8NoBom)

    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
    $listener.Stop()

    $python = Get-Command python -ErrorAction SilentlyContinue
    if (-not $python) { throw "Python is required to serve release fixtures for the installer test" }
    $serverScript = Join-Path $testRoot "fixture_server.py"
    $serverCode = @"
import functools
import http.server
import sys

port = int(sys.argv[1])
root = sys.argv[2]
tag = sys.argv[3]

class Handler(http.server.SimpleHTTPRequestHandler):
    def do_HEAD(self):
        if self.path == "/releases/latest":
            self.send_response(302)
            self.send_header("Location", f"http://127.0.0.1:{port}/releases/tag/{tag}")
            self.end_headers()
            return
        if self.path == f"/releases/tag/{tag}":
            self.send_response(200)
            self.end_headers()
            return
        super().do_HEAD()

    def do_GET(self):
        if self.path == "/releases/latest":
            self.send_response(302)
            self.send_header("Location", f"http://127.0.0.1:{port}/releases/tag/{tag}")
            self.end_headers()
            return
        if self.path == f"/releases/tag/{tag}":
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"ok")
            return
        super().do_GET()

handler = functools.partial(Handler, directory=root)
http.server.ThreadingHTTPServer(("127.0.0.1", port), handler).serve_forever()
"@
    [System.IO.File]::WriteAllText($serverScript, $serverCode, $utf8NoBom)
    $serverOut = Join-Path $testRoot "http-server.out.log"
    $serverErr = Join-Path $testRoot "http-server.err.log"
    $server = Start-Process $python.Source -ArgumentList $serverScript, "$port", $testRoot, $releaseTag -PassThru -WindowStyle Hidden -RedirectStandardOutput $serverOut -RedirectStandardError $serverErr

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
    Remove-Item Env:REFORGE_LATEST_VERSION -ErrorAction SilentlyContinue
    $env:REFORGE_LATEST_URL = "http://127.0.0.1:$port/releases/latest"
    $env:CODEX_HOME = Join-Path $testRoot "codex"
    $env:CLAUDE_HOME = Join-Path $testRoot "claude"
    $env:AGY_CONFIG_HOME = Join-Path $testRoot "agy"
    $env:DSH_HOME = Join-Path $testRoot "dsh"
    $binDir = Join-Path $testRoot "bin"

    # Resolve latest via HTTP 302 redirect (no REFORGE_LATEST_VERSION set)
    & (Join-Path $repoRoot "scripts\install.ps1") -BinDir $binDir
    if ((& (Join-Path $binDir "reforge.exe") --version) -ne "reforge $version") { throw "installed binary version mismatch" }
    if (-not (Test-Path (Join-Path $env:CODEX_HOME "skills\reforge-analyze\SKILL.md"))) { throw "codex skill was not installed" }
    if (-not (Test-Path (Join-Path $env:CODEX_HOME "skills\reforge-analyze\agents\openai.yaml"))) { throw "codex openai.yaml was not installed" }

    # Uppercase SHA-256 digest should normalize and succeed
    $env:REFORGE_LATEST_VERSION = $releaseTag
    [System.IO.File]::WriteAllText((Join-Path $releaseDir "SHA256SUMS"), "$($checksum.ToUpperInvariant())  reforge-windows-x86_64.zip`n", $utf8NoBom)
    & (Join-Path $repoRoot "scripts\install.ps1") -Version $releaseTag -BinDir (Join-Path $testRoot "upper-bin") -SkipSkill
    if ((& (Join-Path $testRoot "upper-bin\reforge.exe") --version) -ne "reforge $version") { throw "uppercase checksum install failed" }
    [System.IO.File]::WriteAllText((Join-Path $releaseDir "SHA256SUMS"), "$checksum  reforge-windows-x86_64.zip`n", $utf8NoBom)

    & (Join-Path $repoRoot "scripts\install.ps1") -Version $releaseTag -BinDir $binDir -Agent claude
    if (-not (Test-Path (Join-Path $env:CLAUDE_HOME "skills\reforge-analyze\SKILL.md"))) { throw "claude skill was not installed" }
    if (Test-Path (Join-Path $env:CLAUDE_HOME "skills\reforge-analyze\agents\openai.yaml")) { throw "claude install should not copy openai.yaml" }

    & (Join-Path $repoRoot "scripts\install.ps1") -Version $releaseTag -BinDir $binDir -Agent agy
    if (-not (Test-Path (Join-Path $env:AGY_CONFIG_HOME "skills\reforge-analyze\SKILL.md"))) { throw "agy skill was not installed" }

    # Default Antigravity global skill path when AGY_CONFIG_HOME is unset (~/.gemini/config)
    $agyDefaultHome = Join-Path $testRoot "agy-default-home"
    New-Item -ItemType Directory -Force -Path $agyDefaultHome | Out-Null
    $psiAgy = New-Object System.Diagnostics.ProcessStartInfo
    $psiAgy.FileName = (Get-Process -Id $PID).Path
    $psiAgy.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$(Join-Path $repoRoot 'scripts\install.ps1')`" -Version $releaseTag -BinDir `"$testRoot\agy-default-bin`" -Agent agy"
    $psiAgy.UseShellExecute = $false
    $psiAgy.RedirectStandardOutput = $true
    $psiAgy.RedirectStandardError = $true
    $psiAgy.EnvironmentVariables["USERPROFILE"] = $agyDefaultHome
    $psiAgy.EnvironmentVariables["HOME"] = $agyDefaultHome
    $psiAgy.EnvironmentVariables.Remove("AGY_CONFIG_HOME")
    $psiAgy.EnvironmentVariables["REFORGE_RELEASE_BASE_URL"] = $env:REFORGE_RELEASE_BASE_URL
    $psiAgy.EnvironmentVariables["REFORGE_LATEST_VERSION"] = $releaseTag
    $psiAgy.EnvironmentVariables["NO_PROXY"] = "127.0.0.1,localhost"
    $procAgy = [System.Diagnostics.Process]::Start($psiAgy)
    $agyOut = $procAgy.StandardOutput.ReadToEndAsync()
    $agyErr = $procAgy.StandardError.ReadToEndAsync()
    $procAgy.WaitForExit()
    if ($procAgy.ExitCode -ne 0) { throw "Default agy install failed: $($agyOut.Result) $($agyErr.Result)" }
    if (-not (Test-Path (Join-Path $agyDefaultHome ".gemini\config\skills\reforge-analyze\SKILL.md"))) {
        throw "Default agy global skill was not installed under ~/.gemini/config"
    }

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

    # Reject Windows ARM64 cleanly
    $env:PROCESSOR_ARCHITEW6432 = "ARM64"
    $armRejected = $false
    try {
        & (Join-Path $repoRoot "scripts\install.ps1") -Version $releaseTag -BinDir (Join-Path $testRoot "arm-bin") -SkipSkill
    } catch {
        $armRejected = $_.Exception.Message -match "x86_64 only.*arm64"
    } finally {
        if ($null -eq $savedEnv["PROCESSOR_ARCHITEW6432"]) { Remove-Item Env:PROCESSOR_ARCHITEW6432 -ErrorAction SilentlyContinue } else { $env:PROCESSOR_ARCHITEW6432 = $savedEnv["PROCESSOR_ARCHITEW6432"] }
    }
    if (-not $armRejected) { throw "Windows ARM64 was not rejected cleanly" }

    # Reject malformed non-64-hex checksum
    [System.IO.File]::WriteAllText((Join-Path $releaseDir "SHA256SUMS"), "not-a-valid-sha256  reforge-windows-x86_64.zip`n", $utf8NoBom)
    $malformedFailed = $false
    try {
        & (Join-Path $repoRoot "scripts\install.ps1") -BinDir (Join-Path $testRoot "malformed-bin")
    } catch {
        $malformedFailed = $_.Exception.Message -match "Valid SHA-256 checksum entry missing"
    }
    if (-not $malformedFailed) { throw "malformed checksum unexpectedly succeeded" }

    # Reject tampered checksum
    [System.IO.File]::WriteAllText((Join-Path $releaseDir "SHA256SUMS"), (('0' * 64) + "  reforge-windows-x86_64.zip`n"), $utf8NoBom)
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
    foreach ($key in $savedEnv.Keys) {
        if ($null -eq $savedEnv[$key]) {
            Remove-Item "Env:$key" -ErrorAction SilentlyContinue
        } else {
            Set-Item "Env:$key" $savedEnv[$key]
        }
    }
    if (Test-Path $testRoot) { Remove-Item -Recurse -Force $testRoot -ErrorAction SilentlyContinue }
}
