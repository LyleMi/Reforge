param(
    [switch]$StubOnly
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$actionScript = Join-Path $repoRoot "scripts\action-run.ps1"
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
$ModeCheck = "check"
$ModeAnalyze = "analyze"
$AnalysisCodebase = "codebase"
$BoolTrue = "true"
$BoolFalse = "false"
$OutExitCodeKey = "exit-code"

function Write-Utf8File {
    param([string]$Path, [string]$Content)
    $parent = Split-Path -Parent $Path
    if ($parent -and -not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    [System.IO.File]::WriteAllText($Path, $Content, $utf8NoBom)
}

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

$psExe = (Get-Process -Id $PID).Path
$testRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("reforge-action-test-" + [System.IO.Path]::GetRandomFileName())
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
        "REFORGE_PR_BASE_SHA", "REFORGE_LATEST_VERSION", "REFORGE_LATEST_URL",
        "GITHUB_EVENT_NAME", "GITHUB_EVENT_PATH", "GITHUB_OUTPUT",
        "GITHUB_STEP_SUMMARY", "RUNNER_TEMP",
        "STUB_INVOCATIONS_LOG", "STUB_FINDINGS", "STUB_EXIT_CODE"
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
    if (-not $StubOnly) {
        $reforgeBin = Find-ReforgeBinary
        $verLine = (& $reforgeBin --version | Out-String).Trim()
        if ($verLine -notmatch '^reforge\s+(\S+)$') {
            throw "Unexpected reforge --version output: $verLine"
        }
        $cliVersion = $Matches[1]
        $releaseTag = "v$cliVersion"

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
        Write-Utf8File (Join-Path $analyzeRepo "reforge.toml") ($baseConfig.Replace("`r`n", "`n") + "`n")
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
        Write-Utf8File (Join-Path $analyzeRepo "src\big.py") ($longPy + "`n")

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

        Write-Utf8File (Join-Path $gitRepo "reforge.toml") ($baseConfig.Replace("`r`n", "`n") + "`n")
        Write-Utf8File (Join-Path $gitRepo "src\clean.py") "def ok(x):`n    return x + 1`n"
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
        Write-Utf8File (Join-Path $gitRepo "src\dirty.py") ($longPy + "`n")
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
        Write-Utf8File (Join-Path $gitRepo "reforge.toml") ($tamperedConfig.Replace("`r`n", "`n") + "`n")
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
        Write-Utf8File (Join-Path $gitRepo "reforge.toml") ($baseConfig.Replace("`r`n", "`n") + "`n")
        Write-Host "[PASS] Case 6: check mode anti-gaming config_tampering guard and allow-config-changes"

        # Case 7: check mode PR auto-diff (<base_sha>...HEAD) and shallow-clone graceful fallback
        Write-Utf8File (Join-Path $gitRepo "src\pr_change.py") ($longPy + "`n")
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
        Write-Utf8File (Join-Path $releaseDir "SHA256SUMS") "$zipHash  reforge-windows-x86_64.zip`n"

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

        Write-Utf8File (Join-Path $releaseDir "SHA256SUMS") (('0' * 64) + "  reforge-windows-x86_64.zip`n")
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
    }

    # ---------- Case 9: Single-scan sidecar flags verification via fake reforge stub ----------
    $stubWorkspace = Join-Path $testRoot "stub-workspace"
    $stubDir = Join-Path $testRoot "stub-bin"
    $stubLog = Join-Path $testRoot "stub-invocations.log"
    New-Item -ItemType Directory -Force -Path $stubWorkspace, $stubDir | Out-Null

    $stubPs1 = Join-Path $stubDir "reforge-stub.ps1"
    $stubCode = @'
$ErrorActionPreference = "Stop"
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
if ($args.Count -ge 1 -and $args[0] -eq "--version") {
    Write-Output "reforge 0.4.0"
    exit 0
}
if ($env:STUB_INVOCATIONS_LOG) {
    [System.IO.File]::AppendAllText($env:STUB_INVOCATIONS_LOG, (($args -join " ") + "`n"), $utf8NoBom)
}
$subcmd = if ($args.Count -ge 1) { [string]$args[0] } else { "" }
$outFormat = ""
$outFile = ""
$jsonOut = ""
$sarifOut = ""
$htmlOut = ""
$hasGate = $false
for ($i = 1; $i -lt $args.Count; $i++) {
    switch ([string]$args[$i]) {
        "--output"       { $i++; if ($i -lt $args.Count) { $outFormat = [string]$args[$i] } }
        "--output-file"  { $i++; if ($i -lt $args.Count) { $outFile = [string]$args[$i] } }
        "--json-output"  { $i++; if ($i -lt $args.Count) { $jsonOut = [string]$args[$i] } }
        "--sarif-output" { $i++; if ($i -lt $args.Count) { $sarifOut = [string]$args[$i] } }
        "--html-output"  { $i++; if ($i -lt $args.Count) { $htmlOut = [string]$args[$i] } }
        "--gate"         { $hasGate = $true; $i++ }
    }
}
function Write-TextFile([string]$p, [string]$c) {
    if (-not $p) { return }
    $dir = Split-Path -Parent $p
    if ($dir -and -not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    [System.IO.File]::WriteAllText($p, $c, $utf8NoBom)
}
$cnt = if ($env:STUB_FINDINGS) { [int]$env:STUB_FINDINGS } else { 1 }
$jsonBody = if ($subcmd -eq "check") {
    $st = if ($cnt -eq 0) { "pass" } else { "fail" }
    "{`"status`":`"$st`",`"scope`":`"working-tree`",`"changed_files`":[],`"finding_count`":$cnt,`"skipped_preexisting`":0,`"findings`":[]}`n"
} else {
    "{`"schema_version`":27,`"summary`":{`"scanned_files`":1,`"issue_count`":$cnt},`"suppression`":{`"evidence_count`":0},`"coverage`":{`"codebase`":{`"status`":`"observed`",`"scanned_files`":1,`"languages`":{},`"rules`":{},`"limitations`":[]}},`"issues`":[]}`n"
}
if ($outFile) {
    if ($outFormat -eq "json") { Write-TextFile $outFile $jsonBody } else { Write-TextFile $outFile "stub human output`n" }
}
if ($jsonOut) { Write-TextFile $jsonOut $jsonBody }
if ($sarifOut) { Write-TextFile $sarifOut "{`"version`":`"2.1.0`",`"runs`":[{`"results`":[]}]}`n" }
if ($htmlOut) { Write-TextFile $htmlOut "<html><script id=`"reforge-report-data`">{}</script></html>`n" }
$code = if ($env:STUB_EXIT_CODE) { [int]$env:STUB_EXIT_CODE } elseif ($hasGate) { 1 } else { 0 }
exit $code
'@
    Write-Utf8File $stubPs1 $stubCode
    $stubCmd = Join-Path $stubDir "reforge.cmd"
    Write-Utf8File $stubCmd "@echo off`r`n`"$psExe`" -NoProfile -InputFormat None -ExecutionPolicy Bypass -File `"$stubPs1`" %*`r`nexit /b %ERRORLEVEL%`r`n"

    $stubJson = Join-Path $testRoot "stub-out\report.json"
    $stubSarif = Join-Path $testRoot "stub-out\report.sarif"
    $stubHtml = Join-Path $testRoot "stub-out\report.html"
    Write-Utf8File $stubLog ""
    $res9 = Invoke-ActionCase "stub-single-scan" @{
        INPUT_MODE           = $ModeAnalyze
        INPUT_PATH           = $stubWorkspace
        INPUT_ANALYSIS       = $AnalysisCodebase
        INPUT_JSON_FILE      = $stubJson
        INPUT_SARIF_FILE     = $stubSarif
        INPUT_HTML_FILE      = $stubHtml
        INPUT_BINARY_PATH    = $stubCmd
        INPUT_STEP_SUMMARY   = $BoolTrue
        STUB_INVOCATIONS_LOG = $stubLog
        STUB_FINDINGS        = "2"
    }
    Assert-True ($res9.ExitCode -eq 0) "stub-single-scan should exit 0. Log:`n$($res9.Log)"
    $invLines = @(Get-Content -LiteralPath $stubLog | Where-Object { $_ -ne "" })
    Assert-True ($invLines.Count -eq 1) "Expected exactly 1 reforge analyze invocation for JSON+SARIF+HTML, got $($invLines.Count): $($invLines -join ' | ')"
    Assert-True ($invLines[0].Contains("--reproducible")) "Single-scan invocation missing --reproducible"
    Assert-True ($invLines[0].Contains("--sarif-output $stubSarif")) "Single-scan invocation missing --sarif-output"
    Assert-True ($invLines[0].Contains("--html-output $stubHtml")) "Single-scan invocation missing --html-output"
    Assert-True ($res9.Outputs["json-file"] -eq $stubJson) "stub-single-scan json-file mismatch"
    Assert-True ($res9.Outputs["sarif-file"] -eq $stubSarif) "stub-single-scan sarif-file mismatch"
    Assert-True ($res9.Outputs["html-file"] -eq $stubHtml) "stub-single-scan html-file mismatch"
    Assert-True ($res9.Outputs["findings-count"] -eq "2") "stub-single-scan findings-count mismatch"

    # Custom --output in extra-args switches JSON to --json-output and still invokes ONCE
    $stubHuman = Join-Path $testRoot "stub-out\custom.txt"
    $stubJson2 = Join-Path $testRoot "stub-out\report2.json"
    $stubSarif2 = Join-Path $testRoot "stub-out\report2.sarif"
    $stubHtml2 = Join-Path $testRoot "stub-out\report2.html"
    Write-Utf8File $stubLog ""
    $res9Custom = Invoke-ActionCase "stub-custom-output" @{
        INPUT_MODE           = $ModeAnalyze
        INPUT_PATH           = $stubWorkspace
        INPUT_ANALYSIS       = $AnalysisCodebase
        INPUT_JSON_FILE      = $stubJson2
        INPUT_SARIF_FILE     = $stubSarif2
        INPUT_HTML_FILE      = $stubHtml2
        INPUT_EXTRA_ARGS     = "--output human --output-file '$stubHuman'"
        INPUT_BINARY_PATH    = $stubCmd
        INPUT_STEP_SUMMARY   = $BoolTrue
        STUB_INVOCATIONS_LOG = $stubLog
        STUB_FINDINGS        = "1"
    }
    Assert-True ($res9Custom.ExitCode -eq 0) "stub-custom-output should exit 0. Log:`n$($res9Custom.Log)"
    $invLines2 = @(Get-Content -LiteralPath $stubLog | Where-Object { $_ -ne "" })
    Assert-True ($invLines2.Count -eq 1) "Expected exactly 1 invocation with custom --output, got $($invLines2.Count)"
    Assert-True ($invLines2[0].Contains("--json-output $stubJson2")) "Custom --output invocation missing --json-output"
    Assert-True ((Test-Path -LiteralPath $stubHuman) -and (Test-Path -LiteralPath $stubJson2) -and (Test-Path -LiteralPath $stubSarif2) -and (Test-Path -LiteralPath $stubHtml2)) "Custom --output missing output files"

    # Gate failure with sidecars invokes ONCE and honors advisory
    $stubGateSarif = Join-Path $testRoot "stub-out\gate.sarif"
    $stubGateHtml = Join-Path $testRoot "stub-out\gate.html"
    Write-Utf8File $stubLog ""
    $res9Gate = Invoke-ActionCase "stub-gate-advisory" @{
        INPUT_MODE           = $ModeAnalyze
        INPUT_PATH           = $stubWorkspace
        INPUT_ANALYSIS       = $AnalysisCodebase
        INPUT_GATE           = "all"
        INPUT_SARIF_FILE     = $stubGateSarif
        INPUT_HTML_FILE      = $stubGateHtml
        INPUT_ADVISORY       = $BoolTrue
        INPUT_BINARY_PATH    = $stubCmd
        INPUT_STEP_SUMMARY   = $BoolTrue
        STUB_INVOCATIONS_LOG = $stubLog
        STUB_FINDINGS        = "3"
        STUB_EXIT_CODE       = "1"
    }
    Assert-True ($res9Gate.ExitCode -eq 0) "stub-gate-advisory should exit 0. Log:`n$($res9Gate.Log)"
    $invLines3 = @(Get-Content -LiteralPath $stubLog | Where-Object { $_ -ne "" })
    Assert-True ($invLines3.Count -eq 1) "Expected exactly 1 invocation on gate failure, got $($invLines3.Count)"
    Assert-True ($res9Gate.Outputs[$OutExitCodeKey] -ne "0") "stub-gate-advisory should preserve non-zero exit-code"
    Assert-True ($res9Gate.Outputs["sarif-file"] -eq $stubGateSarif) "stub-gate-advisory sarif-file mismatch"
    Assert-True ($res9Gate.Outputs["html-file"] -eq $stubGateHtml) "stub-gate-advisory html-file mismatch"
    Write-Host "[PASS] Case 9: single-scan multi-format sidecar invocation verified (1 scan per run)"

    # ---------- Case 10: binary.ps1 hardening (latest redirect + GITHUB_TOKEN + ARM64 detection) ----------
    $binaryHelper = Join-Path $repoRoot "scripts\action\binary.ps1"
    $archCheck = & $psExe -NoProfile -ExecutionPolicy Bypass -Command "function Fail-Action([string]`$m) { throw `$m }; . '$binaryHelper'; `$env:PROCESSOR_ARCHITEW6432 = 'ARM64'; Get-WindowsArchitecture"
    Assert-True ($LASTEXITCODE -eq 0 -and ($archCheck | Out-String).Trim() -eq "arm64") "binary.ps1 Get-WindowsArchitecture failed to detect ARM64: $archCheck"

    $python = Get-Command python -ErrorAction SilentlyContinue
    if ($python) {
        $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
        $listener.Start()
        $port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
        $listener.Stop()

        $authLog = Join-Path $testRoot "latest-auth.txt"
        $redirScript = Join-Path $testRoot "redir_server.py"
        $redirCode = @"
import http.server
import sys

port = int(sys.argv[1])
auth_log = sys.argv[2]

class Handler(http.server.BaseHTTPRequestHandler):
    def _record_and_handle(self):
        auth = self.headers.get("Authorization", "")
        with open(auth_log, "a", encoding="utf-8") as fh:
            fh.write(f"{self.command} {self.path} {auth}\n")
        if self.path == "/LyleMi/Reforge/releases/latest":
            self.send_response(302)
            self.send_header("Location", f"http://127.0.0.1:{port}/LyleMi/Reforge/releases/tag/v0.4.0")
            self.end_headers()
        elif self.path == "/LyleMi/Reforge/releases/tag/v0.4.0":
            self.send_response(200)
            self.end_headers()
            if self.command == "GET":
                self.wfile.write(b"ok")
        else:
            self.send_response(404)
            self.end_headers()
    def do_HEAD(self):
        self._record_and_handle()
    def do_GET(self):
        self._record_and_handle()
    def log_message(self, format, *args):
        pass

http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
"@
        Write-Utf8File $redirScript $redirCode
        $redirServer = Start-Process $python.Source -ArgumentList $redirScript, "$port", $authLog -PassThru -WindowStyle Hidden
        try {
            $deadline = (Get-Date).AddSeconds(15)
            while ($true) {
                $probe = [System.Net.Sockets.TcpClient]::new()
                $ready = $false
                try { $ready = $probe.ConnectAsync("127.0.0.1", $port).Wait(200) -and $probe.Connected } catch {} finally { $probe.Dispose() }
                if ($ready) { break }
                if ((Get-Date) -ge $deadline) { throw "Redirect server failed to start" }
                Start-Sleep -Milliseconds 100
            }

            $resolvedTag = & $psExe -NoProfile -ExecutionPolicy Bypass -Command "function Fail-Action([string]`$m) { throw `$m }; . '$binaryHelper'; `$env:NO_PROXY = '127.0.0.1,localhost'; `$env:REFORGE_LATEST_VERSION = `$null; `$env:REFORGE_LATEST_URL = 'http://127.0.0.1:$port/LyleMi/Reforge/releases/latest'; `$env:GITHUB_TOKEN = 'test-secret-token'; Resolve-ReleaseTag -RequestedVersion 'latest' -Repository 'LyleMi/Reforge'"
            Assert-True ($LASTEXITCODE -eq 0 -and ($resolvedTag | Out-String).Trim() -eq "v0.4.0") "Resolve-ReleaseTag redirect failed: $resolvedTag"
            $authContent = Get-Content -LiteralPath $authLog -Raw
            Assert-True ($authContent.Contains("Bearer test-secret-token")) "Expected Authorization header with GITHUB_TOKEN in redirect request: $authContent"
        } finally {
            if ($redirServer -and -not $redirServer.HasExited) {
                Stop-Process -Id $redirServer.Id -Force -ErrorAction SilentlyContinue
                try { $redirServer.WaitForExit(3000) | Out-Null } catch {}
            }
        }
    }
    Write-Host "[PASS] Case 10: binary.ps1 hardening (latest web redirect, GITHUB_TOKEN, ARM64 detection)"

    Write-Output "github action tests passed"
} finally {
    if (Test-Path -LiteralPath $testRoot) { Remove-Item -LiteralPath $testRoot -Recurse -Force -ErrorAction SilentlyContinue }
}
exit 0
