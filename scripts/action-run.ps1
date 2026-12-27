# Reforge GitHub Action runner for Windows (PowerShell 5.1 and PowerShell 7+ compatible).
# All inputs are consumed exclusively from environment variables to prevent
# expression/shell injection.

$ErrorActionPreference = "Stop"

$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
$ModeCheck = "check"
$ModeAnalyze = "analyze"
$AnalysisCodebase = "codebase"
$AnalysisDataflow = "dataflow"
$FlagReproducible = "--reproducible"
$FlagAnalysis = "--analysis"
$GitRevParse = "rev-parse"

function Fail-Action {
    param([string]$Message)
    Write-Host "::error::$Message"
    exit 1
}

function Write-WarningNote {
    param([string]$Message)
    Write-Host "::warning::$Message"
}

function Parse-BoolInput {
    param(
        [string]$Name,
        [string]$Raw
    )
    $trimmed = if ($null -eq $Raw) { "" } else { $Raw.Trim().ToLowerInvariant() }
    switch ($trimmed) {
        "true"  { return $true }
        "1"     { return $true }
        "yes"   { return $true }
        "false" { return $false }
        "0"     { return $false }
        "no"    { return $false }
        ""      { return $false }
        default { Fail-Action "Invalid boolean value for ${Name}: '$Raw' (expected 'true' or 'false')" }
    }
}

function Write-GitHubOutput {
    param(
        [string]$Key,
        [string]$Value
    )
    if (-not $env:GITHUB_OUTPUT) { return }
    $clean = if ($null -eq $Value) { "" } else { ($Value -replace "[\r\n]", "") }
    $parent = Split-Path -Parent $env:GITHUB_OUTPUT
    if ($parent -and -not (Test-Path $parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    [System.IO.File]::AppendAllText($env:GITHUB_OUTPUT, "${Key}=${clean}`n", $utf8NoBom)
}

function Step-NormalExtraChar {
    param(
        [string]$Raw,
        [int]$Index,
        [hashtable]$Parser
    )
    $ch = $Raw[$Index]
    if ([char]::IsWhiteSpace($ch)) {
        if ($Parser.HasToken) {
            [void]$Parser.Result.Add($Parser.Token.ToString())
            [void]$Parser.Token.Clear()
            $Parser.HasToken = $false
        }
        return $Index
    }
    if ($ch -eq "'") {
        $Parser.State = "single"
        $Parser.HasToken = $true
        return $Index
    }
    if ($ch -eq '"') {
        $Parser.State = "double"
        $Parser.HasToken = $true
        return $Index
    }
    $nextIdx = $Index + 1
    if ($ch -eq '\' -and $nextIdx -lt $Raw.Length -and $Raw[$nextIdx] -in @('"', "'", ' ')) {
        [void]$Parser.Token.Append($Raw[$nextIdx])
        $Parser.HasToken = $true
        return $nextIdx
    }
    [void]$Parser.Token.Append($ch)
    $Parser.HasToken = $true
    return $Index
}

function Step-DoubleExtraChar {
    param(
        [string]$Raw,
        [int]$Index,
        [hashtable]$Parser
    )
    $ch = $Raw[$Index]
    if ($ch -eq '"') {
        $Parser.State = "normal"
        return $Index
    }
    $nextIdx = $Index + 1
    if ($ch -eq '\' -and $nextIdx -lt $Raw.Length -and $Raw[$nextIdx] -in @('"', '\')) {
        [void]$Parser.Token.Append($Raw[$nextIdx])
        return $nextIdx
    }
    [void]$Parser.Token.Append($ch)
    return $Index
}

function Split-ExtraArgs {
    param([string]$Raw)
    if ([string]::IsNullOrWhiteSpace($Raw)) { return ,@() }
    $parser = @{
        State    = "normal"
        Token    = (New-Object System.Text.StringBuilder)
        HasToken = $false
        Result   = (New-Object System.Collections.Generic.List[string])
    }
    for ($i = 0; $i -lt $Raw.Length; $i++) {
        if ($parser.State -eq "normal") {
            $i = Step-NormalExtraChar -Raw $Raw -Index $i -Parser $parser
        } elseif ($parser.State -eq "single") {
            if ($Raw[$i] -eq "'") { $parser.State = "normal" } else { [void]$parser.Token.Append($Raw[$i]) }
        } else {
            $i = Step-DoubleExtraChar -Raw $Raw -Index $i -Parser $parser
        }
    }
    if ($parser.State -ne "normal") { Fail-Action "Unterminated quote in extra-args" }
    if ($parser.HasToken) { [void]$parser.Result.Add($parser.Token.ToString()) }
    return ,($parser.Result.ToArray())
}

function Split-GateRules {
    param([string]$Raw)
    if ([string]::IsNullOrWhiteSpace($Raw)) { return ,@() }
    return ,@($Raw -split '[,\s]+' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
}

function Test-ExtraArgsHasFlag {
    param(
        [string[]]$ExtraArgs,
        [string]$Flag
    )
    foreach ($arg in @($ExtraArgs)) {
        if ($arg -eq $Flag -or $arg.StartsWith("${Flag}=")) { return $true }
    }
    return $false
}

function Invoke-NativeCapture {
    param(
        [string]$Executable,
        [string[]]$Arguments
    )
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $output = & $Executable @Arguments 2>&1
        return @{ ExitCode = $LASTEXITCODE; Output = ($output | Out-String).Trim() }
    } finally {
        $ErrorActionPreference = $prevEap
    }
}

function Invoke-NativeStreaming {
    param(
        [string]$Executable,
        [string[]]$Arguments
    )
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & $Executable @Arguments
        return $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevEap
    }
}

function Resolve-PrBaseSha {
    if ($env:REFORGE_PR_BASE_SHA) { return $env:REFORGE_PR_BASE_SHA.Trim() }
    if ($env:GITHUB_EVENT_NAME -notin @("pull_request", "pull_request_target")) { return "" }
    if (-not $env:GITHUB_EVENT_PATH -or -not (Test-Path -LiteralPath $env:GITHUB_EVENT_PATH -PathType Leaf)) { return "" }
    try {
        $evt = Get-Content -LiteralPath $env:GITHUB_EVENT_PATH -Raw | ConvertFrom-Json
        if ($null -ne $evt.pull_request -and $null -ne $evt.pull_request.base -and $evt.pull_request.base.sha) {
            return ([string]$evt.pull_request.base.sha).Trim()
        }
    } catch {}
    return ""
}

function Resolve-PrDiffRange {
    param(
        [string]$GitExe,
        [string]$GitDir,
        [string]$PrBase
    )
    $catRes = Invoke-NativeCapture -Executable $GitExe -Arguments @("-C", $GitDir, "cat-file", "-e", "${PrBase}^{commit}")
    if ($catRes.ExitCode -ne 0) {
        Write-WarningNote "PR base commit $PrBase is unavailable in local git history (tip: use actions/checkout with fetch-depth: 0); falling back to staged/working-tree scope."
        return ""
    }
    $mbRes = Invoke-NativeCapture -Executable $GitExe -Arguments @("-C", $GitDir, "merge-base", $PrBase, "HEAD")
    $range = if ($mbRes.ExitCode -eq 0) { "${PrBase}...HEAD" } else { "${PrBase}..HEAD" }
    Write-Host "Auto-computed pull request diff range: $range"
    return $range
}

function Test-UnbornHeadStaged {
    param([string]$GitExe, [string]$GitDir)
    $headRes = Invoke-NativeCapture -Executable $GitExe -Arguments @("-C", $GitDir, $GitRevParse, "--verify", "-q", "HEAD")
    if ($headRes.ExitCode -eq 0) { return $false }
    $stagedRes = Invoke-NativeCapture -Executable $GitExe -Arguments @("-C", $GitDir, "diff", "--cached", "--quiet")
    return ($stagedRes.ExitCode -ne 0)
}

function Test-ExplicitDiffScope {
    param([string]$DiffRange, [string[]]$ExtraArgs)
    if ($DiffRange) { return $true }
    foreach ($flag in @("--diff", "--staged", "--files")) {
        if (Test-ExtraArgsHasFlag $ExtraArgs $flag) { return $true }
    }
    return $false
}

function Resolve-GitWorktree {
    param([string]$TargetPath)
    $gitCmd = Get-Command git -ErrorAction SilentlyContinue
    $gitDir = if (Test-Path -LiteralPath $TargetPath -PathType Leaf) { Split-Path -Parent $TargetPath } else { $TargetPath }
    if (-not $gitCmd -or -not (Test-Path -LiteralPath $gitDir -PathType Container)) { return $null }
    $top = Invoke-NativeCapture -Executable $gitCmd.Source -Arguments @("-C", $gitDir, $GitRevParse, "--show-toplevel")
    if ($top.ExitCode -ne 0) { return $null }
    return @{ Exe = $gitCmd.Source; Dir = $gitDir }
}

function Resolve-CheckDiffStrategy {
    param(
        [string]$TargetPath,
        [string]$DiffRange,
        [string[]]$ExtraArgs
    )
    $strategy = @{ Diff = $DiffRange; Staged = $false }
    if (Test-ExplicitDiffScope -DiffRange $DiffRange -ExtraArgs $ExtraArgs) { return $strategy }
    $repo = Resolve-GitWorktree -TargetPath $TargetPath
    if ($null -eq $repo) { return $strategy }

    $prBase = Resolve-PrBaseSha
    if ($prBase -and $prBase -ne ("0" * 40)) {
        $prRange = Resolve-PrDiffRange -GitExe $repo.Exe -GitDir $repo.Dir -PrBase $prBase
        if ($prRange) { $strategy.Diff = $prRange; return $strategy }
    }
    if (Test-UnbornHeadStaged -GitExe $repo.Exe -GitDir $repo.Dir) {
        $strategy.Staged = $true
        Write-Host "No HEAD commit found; falling back to --staged scope."
    }
    return $strategy
}

function Add-AnalysisArgs {
    param(
        [System.Collections.Generic.List[string]]$ArgsList,
        [string]$AnalysisSelection
    )
    if ($AnalysisSelection -eq $AnalysisCodebase -or $AnalysisSelection -eq "both") {
        [void]$ArgsList.Add($FlagAnalysis)
        [void]$ArgsList.Add($AnalysisCodebase)
    }
    if ($AnalysisSelection -eq $AnalysisDataflow -or $AnalysisSelection -eq "both") {
        [void]$ArgsList.Add($FlagAnalysis)
        [void]$ArgsList.Add($AnalysisDataflow)
    }
}

function Write-ReportArtifact {
    param(
        [string]$ReforgeBin,
        [System.Collections.Generic.List[string]]$BaseArgs,
        [string]$Format,
        [string]$OutPath
    )
    $parent = Split-Path -Parent $OutPath
    if ($parent -and -not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    $runArgs = New-Object System.Collections.Generic.List[string]
    foreach ($item in $BaseArgs) { [void]$runArgs.Add($item) }
    [void]$runArgs.Add("--output")
    [void]$runArgs.Add($Format)
    [void]$runArgs.Add("--output-file")
    [void]$runArgs.Add($OutPath)
    Write-Host "Writing $($Format.ToUpperInvariant()) report to $OutPath"
    $code = Invoke-NativeStreaming -Executable $ReforgeBin -Arguments $runArgs.ToArray()
    if ($code -ne 0) { Fail-Action "Failed to generate $Format report at $OutPath (exit code $code)" }
}

. (Join-Path $PSScriptRoot "action\binary.ps1")
. (Join-Path $PSScriptRoot "action\summary.ps1")

# ---------- 1. Read & validate inputs ----------

$mode = if ($env:INPUT_MODE) { $env:INPUT_MODE.Trim().ToLowerInvariant() } else { $ModeCheck }
if (-not $mode) { $mode = $ModeCheck }
if ($mode -ne $ModeCheck -and $mode -ne $ModeAnalyze) {
    Fail-Action "Unsupported mode '$mode' (expected 'check' or 'analyze')"
}

$version = if ($env:INPUT_VERSION) { $env:INPUT_VERSION.Trim() } else { "v0.4.0" }
if (-not $version) { $version = "v0.4.0" }
$targetPath = if ($env:INPUT_PATH) { $env:INPUT_PATH } else { "." }
if (-not $targetPath) { $targetPath = "." }
$configPath = if ($env:INPUT_CONFIG) { $env:INPUT_CONFIG.Trim() } else { "" }
$diffRange = if ($env:INPUT_DIFF) { $env:INPUT_DIFF.Trim() } else { "" }

$analysisRaw = if ($env:INPUT_ANALYSIS) { $env:INPUT_ANALYSIS.Trim().ToLowerInvariant() } else { $AnalysisCodebase }
if (-not $analysisRaw) { $analysisRaw = $AnalysisCodebase }
if ($analysisRaw -notin @($AnalysisCodebase, $AnalysisDataflow, "both")) {
    Fail-Action "Unsupported analysis '$analysisRaw' (expected 'codebase', 'dataflow', or 'both')"
}

$baselinePath = if ($env:INPUT_BASELINE) { $env:INPUT_BASELINE.Trim() } else { "" }
$gateMode = if ($env:INPUT_GATE) { $env:INPUT_GATE.Trim().ToLowerInvariant() } else { "" }
if ($gateMode -and $gateMode -notin @("new", "all")) {
    Fail-Action "Unsupported gate '$gateMode' (expected 'new' or 'all')"
}

$gateRules = Split-GateRules $env:INPUT_GATE_RULES
$advisory = Parse-BoolInput "advisory" $env:INPUT_ADVISORY
$allowConfigChanges = Parse-BoolInput "allow-config-changes" $env:INPUT_ALLOW_CONFIG_CHANGES
$stepSummaryRaw = if ($null -eq $env:INPUT_STEP_SUMMARY -or $env:INPUT_STEP_SUMMARY -eq "") { "true" } else { $env:INPUT_STEP_SUMMARY }
$stepSummaryEnabled = Parse-BoolInput "step-summary" $stepSummaryRaw

$sarifFile = if ($env:INPUT_SARIF_FILE) { $env:INPUT_SARIF_FILE.Trim() } else { "" }
$htmlFile = if ($env:INPUT_HTML_FILE) { $env:INPUT_HTML_FILE.Trim() } else { "" }
$jsonFile = if ($env:INPUT_JSON_FILE) { $env:INPUT_JSON_FILE.Trim() } else { "" }
$extraArgs = Split-ExtraArgs $env:INPUT_EXTRA_ARGS
$binaryInput = if ($env:INPUT_BINARY_PATH) { $env:INPUT_BINARY_PATH.Trim() } else { "" }
$repository = if ($env:INPUT_REPOSITORY) { $env:INPUT_REPOSITORY.Trim() } else { "LyleMi/Reforge" }
if (-not $repository) { $repository = "LyleMi/Reforge" }
if ($repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$') {
    Fail-Action "Invalid repository slug '$repository' (expected 'owner/repo')"
}
$releaseBaseUrl = if ($env:INPUT_RELEASE_BASE_URL) { $env:INPUT_RELEASE_BASE_URL.Trim().TrimEnd('/') } else { "" }

if ($mode -eq $ModeCheck) {
    if ($gateMode -or @($gateRules).Count -gt 0) { Fail-Action "'gate' and 'gate-rules' are only supported when mode is 'analyze'" }
    if ($sarifFile -or $htmlFile) { Fail-Action "'sarif-file' and 'html-file' are only supported when mode is 'analyze'" }
} else {
    if (@($gateRules).Count -gt 0 -and -not $gateMode) { Fail-Action "'gate-rules' requires 'gate' ('new' or 'all')" }
    if ($gateMode -eq "new" -and -not $baselinePath) { Fail-Action "'gate: new' requires 'baseline'" }
    if ($allowConfigChanges) { Write-WarningNote "'allow-config-changes' only applies in 'check' mode and is ignored in 'analyze' mode" }
    if ($diffRange) { Write-WarningNote "'diff' only applies in 'check' mode and is ignored in 'analyze' mode" }
}

# ---------- 2. Prepare temp dirs, execute & summarize ----------

$baseTmp = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [System.IO.Path]::GetTempPath() }
if (-not (Test-Path $baseTmp)) { New-Item -ItemType Directory -Force -Path $baseTmp | Out-Null }
$workTmp = Join-Path $baseTmp ("reforge-action-work-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $workTmp | Out-Null

if (-not $jsonFile) {
    $outTmpDir = Join-Path $baseTmp ("reforge-action-out-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $outTmpDir | Out-Null
    $jsonFile = Join-Path $outTmpDir "reforge-${mode}.json"
}

try {
    $reforgeBin = Resolve-ReforgeBinary -Spec @{
        BinaryInput    = $binaryInput
        Version        = $version
        Repository     = $repository
        ReleaseBaseUrl = $releaseBaseUrl
        WorkTmp        = $workTmp
        BaseTmp        = $baseTmp
    }
    $jsonParent = Split-Path -Parent $jsonFile
    if ($jsonParent -and -not (Test-Path -LiteralPath $jsonParent)) { New-Item -ItemType Directory -Force -Path $jsonParent | Out-Null }

    $rawExitCode = 0
    $emittedSarif = ""
    $emittedHtml = ""

    if ($mode -eq $ModeCheck) {
        $strategy = Resolve-CheckDiffStrategy -TargetPath $targetPath -DiffRange $diffRange -ExtraArgs $extraArgs
        $cmdArgs = New-Object System.Collections.Generic.List[string]
        [void]$cmdArgs.Add($ModeCheck)
        [void]$cmdArgs.Add($targetPath)
        if (-not (Test-ExtraArgsHasFlag $extraArgs $FlagReproducible)) { [void]$cmdArgs.Add($FlagReproducible) }
        if ($configPath) { [void]$cmdArgs.Add("--config"); [void]$cmdArgs.Add($configPath) }
        if ($strategy.Diff) { [void]$cmdArgs.Add("--diff"); [void]$cmdArgs.Add($strategy.Diff) }
        elseif ($strategy.Staged) { [void]$cmdArgs.Add("--staged") }
        if ($analysisRaw -ne $AnalysisCodebase) { Add-AnalysisArgs -ArgsList $cmdArgs -AnalysisSelection $analysisRaw }
        if ($baselinePath) { [void]$cmdArgs.Add("--baseline"); [void]$cmdArgs.Add($baselinePath) }
        if ($allowConfigChanges) { [void]$cmdArgs.Add("--allow-config-changes") }
        [void]$cmdArgs.Add("--output"); [void]$cmdArgs.Add("json"); [void]$cmdArgs.Add("--output-file"); [void]$cmdArgs.Add($jsonFile)
        foreach ($extra in @($extraArgs)) { [void]$cmdArgs.Add($extra) }

        Write-Host "Running: reforge check $targetPath"
        $rawExitCode = Invoke-NativeStreaming -Executable $reforgeBin -Arguments $cmdArgs.ToArray()
    } else {
        $baseArgs = New-Object System.Collections.Generic.List[string]
        [void]$baseArgs.Add($ModeAnalyze)
        [void]$baseArgs.Add($targetPath)
        if (-not (Test-ExtraArgsHasFlag $extraArgs $FlagReproducible)) { [void]$baseArgs.Add($FlagReproducible) }
        if ($configPath) { [void]$baseArgs.Add("--config"); [void]$baseArgs.Add($configPath) }
        Add-AnalysisArgs -ArgsList $baseArgs -AnalysisSelection $analysisRaw
        if ($baselinePath) { [void]$baseArgs.Add("--baseline"); [void]$baseArgs.Add($baselinePath) }
        foreach ($extra in @($extraArgs)) { [void]$baseArgs.Add($extra) }

        $jsonArgs = New-Object System.Collections.Generic.List[string]
        foreach ($item in $baseArgs) { [void]$jsonArgs.Add($item) }
        [void]$jsonArgs.Add("--output"); [void]$jsonArgs.Add("json"); [void]$jsonArgs.Add("--output-file"); [void]$jsonArgs.Add($jsonFile)
        if ($gateMode) { [void]$jsonArgs.Add("--gate"); [void]$jsonArgs.Add($gateMode) }
        foreach ($ruleId in @($gateRules)) { [void]$jsonArgs.Add("--gate-rule"); [void]$jsonArgs.Add($ruleId) }

        Write-Host "Running: reforge analyze $targetPath (analysis=$analysisRaw)"
        $rawExitCode = Invoke-NativeStreaming -Executable $reforgeBin -Arguments $jsonArgs.ToArray()

        if ((Test-Path -LiteralPath $jsonFile -PathType Leaf) -and (Get-Item -LiteralPath $jsonFile).Length -gt 0) {
            if ($sarifFile) { Write-ReportArtifact -ReforgeBin $reforgeBin -BaseArgs $baseArgs -Format "sarif" -OutPath $sarifFile; $emittedSarif = $sarifFile }
            if ($htmlFile) { Write-ReportArtifact -ReforgeBin $reforgeBin -BaseArgs $baseArgs -Format "html" -OutPath $htmlFile; $emittedHtml = $htmlFile }
        }
    }

    $validReport = $false
    $findingsCount = 0
    $summaryLines = New-Object System.Collections.Generic.List[string]
    $statusLabel = if ($rawExitCode -eq 0) { "PASS" } elseif ($advisory) { "FAIL (advisory)" } else { "FAIL" }

    if ((Test-Path -LiteralPath $jsonFile -PathType Leaf) -and (Get-Item -LiteralPath $jsonFile).Length -gt 0) {
        try {
            $data = Get-Content -LiteralPath $jsonFile -Raw | ConvertFrom-Json
            $summaryCtx = @{
                StatusLabel  = $statusLabel
                RawExitCode  = $rawExitCode
                AnalysisReq  = $analysisRaw
                JsonPath     = $jsonFile
                EmittedSarif = $emittedSarif
                EmittedHtml  = $emittedHtml
            }
            $rendered = if ($mode -eq $ModeCheck) {
                Format-CheckReportSummary -Data $data -Ctx $summaryCtx
            } else {
                Format-AnalyzeReportSummary -Data $data -Ctx $summaryCtx
            }
            $validReport = $rendered.Valid
            $findingsCount = $rendered.FindingsCount
            $summaryLines = $rendered.Lines
        } catch {
            Write-WarningNote "Failed to parse Reforge JSON report at ${jsonFile}: $($_.Exception.Message)"
        }
    }

    if ($stepSummaryEnabled -and $env:GITHUB_STEP_SUMMARY) {
        $sumParent = Split-Path -Parent $env:GITHUB_STEP_SUMMARY
        if ($sumParent -and -not (Test-Path -LiteralPath $sumParent)) { New-Item -ItemType Directory -Force -Path $sumParent | Out-Null }
        $bt = [string][char]96
        $md = if ($summaryLines.Count -gt 0) {
            ($summaryLines -join "`n") + "`n"
        } else {
            "## Reforge (${bt}${mode}${bt})`n`n- **Status:** ${bt}ERROR${bt}`n- **Exit code:** ${bt}${rawExitCode}${bt}`n- **Note:** Reforge exited before writing a valid JSON report.`n`n"
        }
        [System.IO.File]::AppendAllText($env:GITHUB_STEP_SUMMARY, $md, $utf8NoBom)
    }

    $emittedJson = if ($validReport -and (Test-Path -LiteralPath $jsonFile -PathType Leaf)) { $jsonFile } else { "" }
    Write-GitHubOutput "exit-code" ([string]$rawExitCode)
    Write-GitHubOutput "findings-count" ([string]$findingsCount)
    Write-GitHubOutput "json-file" $emittedJson
    Write-GitHubOutput "sarif-file" $emittedSarif
    Write-GitHubOutput "html-file" $emittedHtml
    Write-GitHubOutput "binary-path" $reforgeBin

    if ($rawExitCode -ne 0) {
        if ($advisory -and $validReport) {
            Write-Host "Reforge $mode exited with code $rawExitCode ($findingsCount finding(s)); continuing because advisory=true."
            exit 0
        }
        exit $rawExitCode
    }
    exit 0
} finally {
    if (Test-Path -LiteralPath $workTmp) {
        Remove-Item -LiteralPath $workTmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}
