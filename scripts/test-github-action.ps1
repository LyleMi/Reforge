$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$actionScript = Join-Path $repoRoot "scripts\action-run.ps1"
$ModeCheck = "check"
$ModeAnalyze = "analyze"
$AnalysisCodebase = "codebase"
$BoolTrue = "true"
$BoolFalse = "false"
$OutExitCodeKey = "exit-code"

function Find-ReforgeBinary {
    if ($env:REFORGE_TEST_BINARY -and (Test-Path -LiteralPath $env:REFORGE_TEST_BINARY -PathType Leaf)) {
        return (Resolve-Path -LiteralPath $env:REFORGE_TEST_BINARY).Path
    }
    foreach ($candidate in @(
        (Join-Path $repoRoot "target\debug\reforge.exe"),
        (Join-Path $repoRoot "target\release\reforge.exe")
    )) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    throw "reforge.exe not found. Run 'cargo build -p reforge-cli' first or set REFORGE_TEST_BINARY."
}

$reforgeBin = Find-ReforgeBinary
$verLine = (& $reforgeBin --version | Out-String).Trim()
if ($verLine -notmatch '^reforge\s+(\S+)$') {
    throw "Unexpected reforge --version output: $verLine"
}
$cliVersion = $Matches[1]
$releaseTag = "v$cliVersion"

$psExe = (Get-Process -Id $PID).Path
$testRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("reforge-action-test-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $testRoot | Out-Null

function Read-ActionOutputs {
    param([string]$OutputPath)
    $outputs = @{}
    if (-not (Test-Path -LiteralPath $OutputPath)) { return $outputs }
    foreach ($line in @(Get-Content -LiteralPath $OutputPath)) {
        $idx = $line.IndexOf("=")
        if ($idx -gt 0) {
            $outputs[$line.Substring(0, $idx)] = $line.Substring($idx + 1)
        }
    }
    return $outputs
}

function Invoke-ActionCase {
    param(
        [string]$CaseName,
        [hashtable]$EnvVars
    )
    $caseDir = Join-Path $testRoot $CaseName
    New-Item -ItemType Directory -Force -Path $caseDir | Out-Null
    $ghOutput = Join-Path $caseDir "github-output.txt"
    $ghSummary = Join-Path $caseDir "github-summary.md"
    $runnerTemp = Join-Path $caseDir "runner-temp"
    New-Item -ItemType Directory -Force -Path $runnerTemp | Out-Null

    $allActionVars = @(
        "INPUT_MODE", "INPUT_VERSION", "INPUT_PATH", "INPUT_CONFIG", "INPUT_DIFF",
        "INPUT_ANALYSIS", "INPUT_BASELINE", "INPUT_GATE", "INPUT_GATE_RULES",
        "INPUT_ADVISORY", "INPUT_ALLOW_CONFIG_CHANGES", "INPUT_SARIF_FILE",
        "INPUT_HTML_FILE", "INPUT_JSON_FILE", "INPUT_EXTRA_ARGS", "INPUT_BINARY_PATH",
        "INPUT_REPOSITORY", "INPUT_RELEASE_BASE_URL", "INPUT_STEP_SUMMARY",
        "REFORGE_PR_BASE_SHA", "REFORGE_LATEST_VERSION", "GITHUB_EVENT_NAME",
        "GITHUB_EVENT_PATH", "GITHUB_OUTPUT", "GITHUB_STEP_SUMMARY", "RUNNER_TEMP"
    )
    $saved = @{}
    foreach ($k in $allActionVars) {
        $saved[$k] = [System.Environment]::GetEnvironmentVariable($k, "Process")
        [System.Environment]::SetEnvironmentVariable($k, $null, "Process")
    }

    try {
        [System.Environment]::SetEnvironmentVariable("GITHUB_OUTPUT", $ghOutput, "Process")
        [System.Environment]::SetEnvironmentVariable("GITHUB_STEP_SUMMARY", $ghSummary, "Process")
        [System.Environment]::SetEnvironmentVariable("RUNNER_TEMP", $runnerTemp, "Process")
        foreach ($k in $EnvVars.Keys) {
            [System.Environment]::SetEnvironmentVariable($k, [string]$EnvVars[$k], "Process")
        }

        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            $stdout = & $psExe -NoProfile -ExecutionPolicy Bypass -File $actionScript 2>&1
            $exitCode = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevEap
        }

        $summaryText = if (Test-Path -LiteralPath $ghSummary) { Get-Content -LiteralPath $ghSummary -Raw } else { "" }
        return @{
            ExitCode = $exitCode
            Outputs  = (Read-ActionOutputs -OutputPath $ghOutput)
            Summary  = $summaryText
            Log      = ($stdout | Out-String)
        }
    } finally {
        foreach ($k in $allActionVars) {
            [System.Environment]::SetEnvironmentVariable($k, $saved[$k], "Process")
        }
    }
}

function Assert-True {
    param(
        [bool]$Condition,
        [string]$Message
    )
    if (-not $Condition) {
        throw "Assertion failed: $Message"
    }
}

function Invoke-Git {
    param(
        [string]$RepoDir,
        [string[]]$GitArgs
    )
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $out = & git -C $RepoDir @GitArgs 2>&1
        if ($LASTEXITCODE -ne 0) {
            throw "git $($GitArgs -join ' ') failed: $($out | Out-String)"
        }
        return ($out | Out-String).Trim()
    } finally {
        $ErrorActionPreference = $prevEap
    }
}

try {
    # ---------- Fixture 1: analyze workspace with deterministic large_file finding ----------
    $analyzeRepo = Join-Path $testRoot "analyze workspace"
    New-Item -ItemType Directory -Force -Path (Join-Path $analyzeRepo "src") | Out-Null
    $baseConfig = @"
version = 2

[analysis]
enabled = ["codebase"]

[rules]
enable = [
  "reforge.codebase.large_file",
  "reforge.codebase.anti_gaming",
]
disable = []
enforce = []

[codebase]
max-file-lines = 10
"@
    Set-Content -LiteralPath (Join-Path $analyzeRepo "reforge.toml") -Value $baseConfig -Encoding UTF8
    $longPy = @(
        "def compute(x):",
        "    a = x + 1",
        "    b = a + 2",
        "    c = b + 3",
        "    d = c + 4",
        "    e = d + 5",
        "    f = e + 6",
        "    g = f + 7",
        "    h = g + 8",
        "    i = h + 9",
        "    j = i + 10",
        "    k = j + 11",
        "    return k"
    ) -join "`n"
    Set-Content -LiteralPath (Join-Path $analyzeRepo "src\big.py") -Value $longPy -Encoding UTF8

    # Case 1: analyze mode with JSON, SARIF, HTML, step summary, and space in path + quoted extra-args
    $outJson = Join-Path $testRoot "out\report.json"
    $outSarif = Join-Path $testRoot "out\report.sarif"
    $outHtml = Join-Path $testRoot "out\report.html"
    $res1 = Invoke-ActionCase "analyze-full" @{
        INPUT_MODE         = $ModeAnalyze
        INPUT_PATH         = $analyzeRepo
        INPUT_ANALYSIS     = $AnalysisCodebase
        INPUT_JSON_FILE    = $outJson
        INPUT_SARIF_FILE   = $outSarif
        INPUT_HTML_FILE    = $outHtml
        INPUT_EXTRA_ARGS   = "--ignore-path 'nonexistent dir/*' --ignore-path `"`$(echo_not_eval)`""
        INPUT_BINARY_PATH  = $reforgeBin
        INPUT_STEP_SUMMARY = $BoolTrue
    }
    Assert-True ($res1.ExitCode -eq 0) "analyze-full should exit 0. Log:`n$($res1.Log)"
    Assert-True ($res1.Outputs[$OutExitCodeKey] -eq "0") "analyze-full exit-code output should be 0"
    Assert-True ([int]$res1.Outputs["findings-count"] -ge 1) "analyze-full should report >= 1 finding, got $($res1.Outputs['findings-count'])"
    Assert-True ($res1.Outputs["json-file"] -eq $outJson) "analyze-full json-file output mismatch"
    Assert-True ($res1.Outputs["sarif-file"] -eq $outSarif) "analyze-full sarif-file output mismatch"
    Assert-True ($res1.Outputs["html-file"] -eq $outHtml) "analyze-full html-file output mismatch"
    Assert-True ($res1.Outputs["binary-path"] -eq $reforgeBin) "analyze-full binary-path output mismatch"

    $reportObj = Get-Content -LiteralPath $outJson -Raw | ConvertFrom-Json
    Assert-True ($reportObj.schema_version -eq 27) "JSON report must be schema 27"
    $sarifObj = Get-Content -LiteralPath $outSarif -Raw | ConvertFrom-Json
    Assert-True ($sarifObj.version -eq "2.1.0") "SARIF report must be 2.1.0"
    Assert-True (@($sarifObj.runs[0].results).Count -ge 1) "SARIF report must contain results"
    $htmlText = Get-Content -LiteralPath $outHtml -Raw
    Assert-True ($htmlText.Contains("reforge-report-data")) "HTML report must embed report payload"
    Assert-True ($res1.Summary.Contains("## Reforge (``analyze``)")) "Step summary missing analyze heading"
    Assert-True ($res1.Summary.Contains("### Coverage receipts")) "Step summary missing coverage receipts"
    Assert-True ($res1.Summary.Contains("reforge.codebase.large_file")) "Step summary missing large_file finding"
    Write-Host "[PASS] Case 1: analyze mode with JSON, SARIF, HTML, step summary, and safe quoting"

    # Case 2: analyze mode with failing gate (advisory=false vs advisory=true)
    $gateSarif = Join-Path $testRoot "out\gate.sarif"
    $res2Fail = Invoke-ActionCase "analyze-gate-fail" @{
        INPUT_MODE         = $ModeAnalyze
        INPUT_PATH         = $analyzeRepo
        INPUT_ANALYSIS     = $AnalysisCodebase
        INPUT_GATE         = "all"
        INPUT_GATE_RULES   = "reforge.codebase.large_file"
        INPUT_SARIF_FILE   = $gateSarif
        INPUT_ADVISORY     = $BoolFalse
        INPUT_BINARY_PATH  = $reforgeBin
        INPUT_STEP_SUMMARY = $BoolTrue
    }
    Assert-True ($res2Fail.ExitCode -ne 0) "analyze-gate-fail should exit non-zero"
    Assert-True ($res2Fail.Outputs[$OutExitCodeKey] -ne "0") "analyze-gate-fail output exit-code should be non-zero"
    Assert-True ([int]$res2Fail.Outputs["findings-count"] -ge 1) "analyze-gate-fail should report findings"
    Assert-True (Test-Path -LiteralPath $gateSarif) "SARIF should still be emitted when gate fails"
    Assert-True ($res2Fail.Summary.Contains("``FAIL``")) "Step summary should report FAIL"

    $res2Adv = Invoke-ActionCase "analyze-gate-advisory" @{
        INPUT_MODE         = $ModeAnalyze
        INPUT_PATH         = $analyzeRepo
        INPUT_ANALYSIS     = $AnalysisCodebase
        INPUT_GATE         = "all"
        INPUT_GATE_RULES   = "reforge.codebase.large_file"
        INPUT_ADVISORY     = $BoolTrue
        INPUT_BINARY_PATH  = $reforgeBin
        INPUT_STEP_SUMMARY = $BoolTrue
    }
    Assert-True ($res2Adv.ExitCode -eq 0) "analyze-gate-advisory should exit 0. Log:`n$($res2Adv.Log)"
    Assert-True ($res2Adv.Outputs[$OutExitCodeKey] -ne "0") "analyze-gate-advisory should preserve raw non-zero exit-code"
    Assert-True ([int]$res2Adv.Outputs["findings-count"] -ge 1) "analyze-gate-advisory should report findings"
    Assert-True ($res2Adv.Summary.Contains("FAIL (advisory)")) "Step summary should report FAIL (advisory)"
    Write-Host "[PASS] Case 2: analyze gate failure and advisory mode"

    # Case 3: analyze mode with analysis=both and default runner temp JSON output
    $res3 = Invoke-ActionCase "analyze-both" @{
        INPUT_MODE         = $ModeAnalyze
        INPUT_PATH         = $analyzeRepo
        INPUT_ANALYSIS     = "both"
        INPUT_BINARY_PATH  = $reforgeBin
        INPUT_STEP_SUMMARY = $BoolTrue
    }
    Assert-True ($res3.ExitCode -eq 0) "analyze-both should exit 0. Log:`n$($res3.Log)"
    Assert-True (Test-Path -LiteralPath $res3.Outputs["json-file"]) "Default temp json-file should exist after run"
    Assert-True ($res3.Summary.Contains("``codebase``") -and $res3.Summary.Contains("``dataflow``")) "Step summary should show both codebase and dataflow coverage receipts"
    Write-Host "[PASS] Case 3: analyze both (codebase + dataflow) with default temp JSON"

    # ---------- Fixture 2: temp git repo for check mode ----------
    $gitRepo = Join-Path $testRoot "check-git-repo"
    New-Item -ItemType Directory -Force -Path (Join-Path $gitRepo "src") | Out-Null
    Invoke-Git $gitRepo @("init") | Out-Null
    Invoke-Git $gitRepo @("config", "user.email", "ci@example.com") | Out-Null
    Invoke-Git $gitRepo @("config", "user.name", "Reforge CI") | Out-Null

    Set-Content -LiteralPath (Join-Path $gitRepo "reforge.toml") -Value $baseConfig -Encoding UTF8
    Set-Content -LiteralPath (Join-Path $gitRepo "src\clean.py") -Value "def ok(x):`n    return x + 1`n" -Encoding UTF8
    Invoke-Git $gitRepo @("add", ".") | Out-Null
    Invoke-Git $gitRepo @("commit", "-m", "initial clean commit") | Out-Null
    $baseSha = Invoke-Git $gitRepo @("show", "-s", "--format=%H", "HEAD")

    # Case 4: check mode on clean git repo
    $res4 = Invoke-ActionCase "check-clean" @{
        INPUT_MODE         = $ModeCheck
        INPUT_PATH         = $gitRepo
        INPUT_BINARY_PATH  = $reforgeBin
        INPUT_STEP_SUMMARY = $BoolTrue
    }
    Assert-True ($res4.ExitCode -eq 0) "check-clean should exit 0. Log:`n$($res4.Log)"
    Assert-True ($res4.Outputs[$OutExitCodeKey] -eq "0") "check-clean exit-code should be 0"
    Assert-True ($res4.Outputs["findings-count"] -eq "0") "check-clean findings-count should be 0"
    Assert-True ($res4.Summary.Contains("``PASS``")) "check-clean summary should report PASS"
    Write-Host "[PASS] Case 4: check mode on clean git repo"

    # Case 5: check mode on dirty working-tree change (blocking + advisory)
    Set-Content -LiteralPath (Join-Path $gitRepo "src\dirty.py") -Value $longPy -Encoding UTF8
    $res5Fail = Invoke-ActionCase "check-dirty-fail" @{
        INPUT_MODE         = $ModeCheck
        INPUT_PATH         = $gitRepo
        INPUT_ADVISORY     = $BoolFalse
        INPUT_BINARY_PATH  = $reforgeBin
        INPUT_STEP_SUMMARY = $BoolTrue
    }
    Assert-True ($res5Fail.ExitCode -ne 0) "check-dirty-fail should fail on dirty oversized file"
    Assert-True ($res5Fail.Outputs[$OutExitCodeKey] -ne "0") "check-dirty-fail output exit-code should be non-zero"
    Assert-True ([int]$res5Fail.Outputs["findings-count"] -ge 1) "check-dirty-fail should report >= 1 finding"
    Assert-True ($res5Fail.Summary.Contains("reforge.codebase.large_file")) "check-dirty-fail summary missing rule"
    Assert-True ($res5Fail.Summary.Contains("src/dirty.py")) "check-dirty-fail summary missing file location"

    $res5Adv = Invoke-ActionCase "check-dirty-advisory" @{
        INPUT_MODE         = $ModeCheck
        INPUT_PATH         = $gitRepo
        INPUT_ADVISORY     = $BoolTrue
        INPUT_BINARY_PATH  = $reforgeBin
        INPUT_STEP_SUMMARY = $BoolTrue
    }
    Assert-True ($res5Adv.ExitCode -eq 0) "check-dirty-advisory should exit 0. Log:`n$($res5Adv.Log)"
    Assert-True ($res5Adv.Outputs[$OutExitCodeKey] -ne "0") "check-dirty-advisory should preserve raw non-zero exit-code"
    Assert-True ([int]$res5Adv.Outputs["findings-count"] -ge 1) "check-dirty-advisory should report >= 1 finding"
    Assert-True ($res5Adv.Summary.Contains("FAIL (advisory)")) "check-dirty-advisory summary should report FAIL (advisory)"
    Remove-Item -LiteralPath (Join-Path $gitRepo "src\dirty.py") -Force
    Write-Host "[PASS] Case 5: check mode on dirty working-tree change (blocking + advisory)"

    # Case 6: check mode anti-gaming config_tampering guard + allow-config-changes
    $tamperedConfig = $baseConfig.Replace("max-file-lines = 10", "max-file-lines = 999")
    Set-Content -LiteralPath (Join-Path $gitRepo "reforge.toml") -Value $tamperedConfig -Encoding UTF8
    $res6Block = Invoke-ActionCase "check-config-tamper" @{
        INPUT_MODE                 = $ModeCheck
        INPUT_PATH                 = $gitRepo
        INPUT_ALLOW_CONFIG_CHANGES = $BoolFalse
        INPUT_BINARY_PATH          = $reforgeBin
        INPUT_STEP_SUMMARY         = $BoolTrue
    }
    Assert-True ($res6Block.ExitCode -ne 0) "check-config-tamper should block weakening reforge.toml"
    Assert-True ($res6Block.Summary.Contains("reforge.anti_gaming.config_tampering")) "check-config-tamper should report config_tampering"

    $res6Allow = Invoke-ActionCase "check-config-allow" @{
        INPUT_MODE                 = $ModeCheck
        INPUT_PATH                 = $gitRepo
        INPUT_ALLOW_CONFIG_CHANGES = $BoolTrue
        INPUT_BINARY_PATH          = $reforgeBin
        INPUT_STEP_SUMMARY         = $BoolTrue
    }
    Assert-True ($res6Allow.ExitCode -eq 0) "check-config-allow should pass with allow-config-changes=true. Log:`n$($res6Allow.Log)"
    Assert-True ($res6Allow.Outputs["findings-count"] -eq "0") "check-config-allow should have 0 findings"
    Set-Content -LiteralPath (Join-Path $gitRepo "reforge.toml") -Value $baseConfig -Encoding UTF8
    Write-Host "[PASS] Case 6: check mode anti-gaming config_tampering guard and allow-config-changes"

    # Case 7: check mode PR auto-diff (<base_sha>...HEAD) and shallow-clone graceful fallback
    Set-Content -LiteralPath (Join-Path $gitRepo "src\pr_change.py") -Value $longPy -Encoding UTF8
    Invoke-Git $gitRepo @("add", "src/pr_change.py") | Out-Null
    Invoke-Git $gitRepo @("commit", "-m", "add oversized pr file") | Out-Null

    $res7Pr = Invoke-ActionCase "check-pr-autodiff" @{
        INPUT_MODE          = $ModeCheck
        INPUT_PATH          = $gitRepo
        INPUT_ADVISORY      = $BoolTrue
        INPUT_BINARY_PATH   = $reforgeBin
        GITHUB_EVENT_NAME   = "pull_request"
        REFORGE_PR_BASE_SHA = $baseSha
        INPUT_STEP_SUMMARY  = $BoolTrue
    }
    Assert-True ($res7Pr.ExitCode -eq 0) "check-pr-autodiff (advisory) should exit 0. Log:`n$($res7Pr.Log)"
    Assert-True ($res7Pr.Outputs[$OutExitCodeKey] -ne "0") "check-pr-autodiff should detect finding in PR diff"
    $prJson = Get-Content -LiteralPath $res7Pr.Outputs["json-file"] -Raw | ConvertFrom-Json
    Assert-True ($prJson.scope -eq "diff:${baseSha}...HEAD") "PR auto-diff scope expected diff:${baseSha}...HEAD, got $($prJson.scope)"

    $res7Shallow = Invoke-ActionCase "check-pr-shallow-fallback" @{
        INPUT_MODE          = $ModeCheck
        INPUT_PATH          = $gitRepo
        INPUT_BINARY_PATH   = $reforgeBin
        GITHUB_EVENT_NAME   = "pull_request"
        REFORGE_PR_BASE_SHA = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
        INPUT_STEP_SUMMARY  = $BoolTrue
    }
    Assert-True ($res7Shallow.ExitCode -eq 0) "check-pr-shallow-fallback should gracefully fall back on clean tree. Log:`n$($res7Shallow.Log)"
    Assert-True ($res7Shallow.Log.Contains("::warning::")) "check-pr-shallow-fallback should emit a helpful warning"
    Write-Host "[PASS] Case 7: check mode PR auto-diff and shallow-clone fallback"

    # Case 8: verified offline release download + tampered SHA256SUMS rejection
    $releaseDir = Join-Path $testRoot "releases\$releaseTag"
    $pkgDir = Join-Path $testRoot "pkg"
    New-Item -ItemType Directory -Force -Path $releaseDir, $pkgDir | Out-Null
    Copy-Item -LiteralPath $reforgeBin -Destination (Join-Path $pkgDir "reforge.exe")
    $zipPath = Join-Path $releaseDir "reforge-windows-x86_64.zip"
    Compress-Archive -Path (Join-Path $pkgDir "*") -DestinationPath $zipPath -Force
    $zipHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $zipPath).Hash.ToLowerInvariant()
    Set-Content -LiteralPath (Join-Path $releaseDir "SHA256SUMS") -Value "$zipHash  reforge-windows-x86_64.zip" -Encoding ASCII

    $fileBaseUri = ([Uri](Join-Path $testRoot "releases")).AbsoluteUri
    $res8Ok = Invoke-ActionCase "download-verified" @{
        INPUT_MODE             = $ModeCheck
        INPUT_PATH             = $gitRepo
        INPUT_VERSION          = $releaseTag
        INPUT_RELEASE_BASE_URL = $fileBaseUri
        INPUT_STEP_SUMMARY     = $BoolFalse
    }
    Assert-True ($res8Ok.ExitCode -eq 0) "download-verified should pass. Log:`n$($res8Ok.Log)"
    Assert-True (Test-Path -LiteralPath $res8Ok.Outputs["binary-path"]) "download-verified should emit valid binary-path"

    Set-Content -LiteralPath (Join-Path $releaseDir "SHA256SUMS") -Value (('0' * 64) + "  reforge-windows-x86_64.zip") -Encoding ASCII
    $res8Tamper = Invoke-ActionCase "download-tampered" @{
        INPUT_MODE             = $ModeCheck
        INPUT_PATH             = $gitRepo
        INPUT_VERSION          = $releaseTag
        INPUT_RELEASE_BASE_URL = $fileBaseUri
        INPUT_STEP_SUMMARY     = $BoolFalse
    }
    Assert-True ($res8Tamper.ExitCode -ne 0) "download-tampered must fail on SHA256 mismatch"
    Assert-True ($res8Tamper.Log.Contains("SHA-256 verification failed")) "download-tampered should explain SHA-256 mismatch"
    Write-Host "[PASS] Case 8: verified release download and tampered SHA256SUMS rejection"

    Write-Output "github action tests passed"
} finally {
    if (Test-Path -LiteralPath $testRoot) { Remove-Item -LiteralPath $testRoot -Recurse -Force -ErrorAction SilentlyContinue }
}
exit 0
