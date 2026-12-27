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

function Resolve-DefaultVersion {
    $cargoToml = Join-Path (Split-Path -Parent $PSScriptRoot) "Cargo.toml"
    if (Test-Path -LiteralPath $cargoToml -PathType Leaf) {
        $inPackage = $false
        foreach ($line in @(Get-Content -LiteralPath $cargoToml)) {
            $trimmed = $line.Trim()
            if ($trimmed -eq "[workspace.package]") { $inPackage = $true; continue }
            if ($inPackage -and $trimmed.StartsWith("[")) { break }
            if ($inPackage -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
                return "v$($Matches[1])"
            }
        }
    }
    return "v0.5.0"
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

function Test-IsPrEvent {
    return ($env:GITHUB_EVENT_NAME -in @("pull_request", "pull_request_target"))
}

function Resolve-PrBaseSha {
    if ($env:REFORGE_PR_BASE_SHA) { return $env:REFORGE_PR_BASE_SHA.Trim() }
    if (-not (Test-IsPrEvent)) { return "" }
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
        Fail-Action "PR base commit $PrBase is unavailable in local git history (shallow clone). Configure actions/checkout with 'fetch-depth: 0' or pass an explicit 'diff' input so pull request checks do not silently skip changed files."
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
        $strategy.Diff = Resolve-PrDiffRange -GitExe $repo.Exe -GitDir $repo.Dir -PrBase $prBase
        return $strategy
    } elseif (Test-IsPrEvent) {
        Fail-Action "Pull request base SHA is unavailable. Configure actions/checkout with 'fetch-depth: 0' and pass an explicit 'diff' input if event metadata is omitted."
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

function Ensure-ParentDirectory {
    param([string]$FilePath)
    if (-not $FilePath) { return }
    $parent = Split-Path -Parent $FilePath
    if ($parent -and -not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
}

function Test-NonEmptyFile {
    param([string]$FilePath)
    return ([bool]$FilePath -and (Test-Path -LiteralPath $FilePath -PathType Leaf) -and (Get-Item -LiteralPath $FilePath).Length -gt 0)
}

. (Join-Path $PSScriptRoot "action\args.ps1")
. (Join-Path $PSScriptRoot "action\binary.ps1")

# ---------- 1. Read & validate inputs ----------

$mode = if ($env:INPUT_MODE) { $env:INPUT_MODE.Trim().ToLowerInvariant() } else { $ModeCheck }
if (-not $mode) { $mode = $ModeCheck }
if ($mode -ne $ModeCheck -and $mode -ne $ModeAnalyze) {
    Fail-Action "Unsupported mode '$mode' (expected 'check' or 'analyze')"
}

$defaultVersion = Resolve-DefaultVersion
$version = if ($env:INPUT_VERSION) { $env:INPUT_VERSION.Trim() } else { $defaultVersion }
if (-not $version) { $version = $defaultVersion }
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
$jsonFileInput = if ($env:INPUT_JSON_FILE) { $env:INPUT_JSON_FILE.Trim() } else { "" }
$jsonFile = $jsonFileInput
$extraArgs = Split-ExtraArgs $env:INPUT_EXTRA_ARGS
$binaryInput = if ($env:INPUT_BINARY_PATH) { $env:INPUT_BINARY_PATH.Trim() } else { "" }
$repository = if ($env:INPUT_REPOSITORY) { $env:INPUT_REPOSITORY.Trim() } else { "LyleMi/Reforge" }
if (-not $repository) { $repository = "LyleMi/Reforge" }
if ($repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$') {
    Fail-Action "Invalid repository slug '$repository' (expected 'owner/repo')"
}
$releaseBaseUrl = if ($env:INPUT_RELEASE_BASE_URL) { $env:INPUT_RELEASE_BASE_URL.Trim().TrimEnd('/') } else { "" }

if (Test-ExtraArgsHasFlag $extraArgs $FlagAnalysis) {
    Fail-Action "Use the 'analysis' input instead of passing '--analysis' in extra-args"
}
if ($configPath -and (Test-ExtraArgsHasFlag $extraArgs "--config")) {
    Fail-Action "Conflicting '--config' in extra-args while 'config' input is already set"
}
if ($baselinePath -and (Test-ExtraArgsHasFlag $extraArgs "--baseline")) {
    Fail-Action "Conflicting '--baseline' in extra-args while 'baseline' input is already set"
}

$FlagOutputFile = "--output-file"
if ($mode -eq $ModeCheck) {
    if ((Test-ExtraArgsHasFlag $extraArgs "--output") -or (Test-ExtraArgsHasFlag $extraArgs $FlagOutputFile)) {
        Fail-Action "Do not pass '--output' or '--output-file' in extra-args in check mode; use the 'json-file' input instead"
    }
    if ($diffRange -and ((Test-ExtraArgsHasFlag $extraArgs "--diff") -or (Test-ExtraArgsHasFlag $extraArgs "--staged") -or (Test-ExtraArgsHasFlag $extraArgs "--files"))) {
        Fail-Action "Conflicting diff scope flag in extra-args while 'diff' input is already set"
    }
    if ($gateMode -or @($gateRules).Count -gt 0) { Fail-Action "'gate' and 'gate-rules' are only supported when mode is 'analyze'" }
    if ($sarifFile -or $htmlFile) { Fail-Action "'sarif-file' and 'html-file' are only supported when mode is 'analyze'" }
} else {
    if ($gateMode -and (Test-ExtraArgsHasFlag $extraArgs "--gate")) { Fail-Action "Conflicting '--gate' in extra-args while 'gate' input is already set" }
    if (@($gateRules).Count -gt 0 -and (Test-ExtraArgsHasFlag $extraArgs "--gate-rule")) { Fail-Action "Conflicting '--gate-rule' in extra-args while 'gate-rules' input is already set" }
    if ($sarifFile -and (Test-ExtraArgsHasFlag $extraArgs "--sarif-output")) { Fail-Action "Conflicting '--sarif-output' in extra-args while 'sarif-file' input is already set" }
    if ($htmlFile -and (Test-ExtraArgsHasFlag $extraArgs "--html-output")) { Fail-Action "Conflicting '--html-output' in extra-args while 'html-file' input is already set" }
    if ($jsonFileInput -and (Test-ExtraArgsHasFlag $extraArgs "--json-output")) { Fail-Action "Conflicting '--json-output' in extra-args while 'json-file' input is already set" }
    if (@($gateRules).Count -gt 0 -and -not $gateMode) { Fail-Action "'gate-rules' requires 'gate' ('new' or 'all')" }
    if ($gateMode -eq "new" -and -not $baselinePath) { Fail-Action "'gate: new' requires 'baseline'" }
    if ($allowConfigChanges) { Write-WarningNote "'allow-config-changes' only applies in 'check' mode and is ignored in 'analyze' mode" }
    if ($diffRange) { Write-WarningNote "'diff' only applies in 'check' mode and is ignored in 'analyze' mode" }
}

# ---------- 2. Prepare temp dirs, execute & summarize ----------

$baseTmp = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [System.IO.Path]::GetTempPath() }
if (-not (Test-Path $baseTmp)) { New-Item -ItemType Directory -Force -Path $baseTmp | Out-Null }
$workTmp = Join-Path $baseTmp ("reforge-action-work-" + [System.IO.Path]::GetRandomFileName())
New-Item -ItemType Directory -Force -Path $workTmp | Out-Null

if (-not $jsonFile) {
    $outTmpDir = Join-Path $baseTmp ("reforge-action-out-" + [System.IO.Path]::GetRandomFileName())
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
    Ensure-ParentDirectory $jsonFile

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
        Add-AnalysisArgs -ArgsList $cmdArgs -AnalysisSelection $analysisRaw
        if ($baselinePath) { [void]$cmdArgs.Add("--baseline"); [void]$cmdArgs.Add($baselinePath) }
        if ($allowConfigChanges -and -not (Test-ExtraArgsHasFlag $extraArgs "--allow-config-changes")) {
            [void]$cmdArgs.Add("--allow-config-changes")
        }
        [void]$cmdArgs.Add("--output"); [void]$cmdArgs.Add("json"); [void]$cmdArgs.Add($FlagOutputFile); [void]$cmdArgs.Add($jsonFile)
        foreach ($extra in @($extraArgs)) { [void]$cmdArgs.Add($extra) }

        Write-Host "Running: reforge check $targetPath (analysis=$analysisRaw)"
        $rawExitCode = Invoke-NativeStreaming -Executable $reforgeBin -Arguments $cmdArgs.ToArray()
    } else {
        $cmdArgs = New-Object System.Collections.Generic.List[string]
        [void]$cmdArgs.Add($ModeAnalyze)
        [void]$cmdArgs.Add($targetPath)
        if (-not (Test-ExtraArgsHasFlag $extraArgs $FlagReproducible)) { [void]$cmdArgs.Add($FlagReproducible) }
        if ($configPath) { [void]$cmdArgs.Add("--config"); [void]$cmdArgs.Add($configPath) }
        Add-AnalysisArgs -ArgsList $cmdArgs -AnalysisSelection $analysisRaw
        if ($baselinePath) { [void]$cmdArgs.Add("--baseline"); [void]$cmdArgs.Add($baselinePath) }

        if ((Test-ExtraArgsHasFlag $extraArgs "--output") -or (Test-ExtraArgsHasFlag $extraArgs $FlagOutputFile)) {
            [void]$cmdArgs.Add("--json-output")
            [void]$cmdArgs.Add($jsonFile)
        } else {
            [void]$cmdArgs.Add("--output")
            [void]$cmdArgs.Add("json")
            [void]$cmdArgs.Add($FlagOutputFile)
            [void]$cmdArgs.Add($jsonFile)
        }

        if ($sarifFile) {
            Ensure-ParentDirectory $sarifFile
            [void]$cmdArgs.Add("--sarif-output")
            [void]$cmdArgs.Add($sarifFile)
        }
        if ($htmlFile) {
            Ensure-ParentDirectory $htmlFile
            [void]$cmdArgs.Add("--html-output")
            [void]$cmdArgs.Add($htmlFile)
        }

        if ($gateMode) { [void]$cmdArgs.Add("--gate"); [void]$cmdArgs.Add($gateMode) }
        foreach ($ruleId in @($gateRules)) { [void]$cmdArgs.Add("--gate-rule"); [void]$cmdArgs.Add($ruleId) }
        foreach ($extra in @($extraArgs)) { [void]$cmdArgs.Add($extra) }

        Write-Host "Running: reforge analyze $targetPath (analysis=$analysisRaw)"
        $rawExitCode = Invoke-NativeStreaming -Executable $reforgeBin -Arguments $cmdArgs.ToArray()

        $jsonReady = Test-NonEmptyFile $jsonFile
        if ($sarifFile) {
            if (Test-NonEmptyFile $sarifFile) {
                $emittedSarif = $sarifFile
            } elseif ($jsonReady) {
                Fail-Action "Failed to generate SARIF report at $sarifFile"
            }
        }
        if ($htmlFile) {
            if (Test-NonEmptyFile $htmlFile) {
                $emittedHtml = $htmlFile
            } elseif ($jsonReady) {
                Fail-Action "Failed to generate HTML report at $htmlFile"
            }
        }
    }

    $validReport = $false
    $findingsCount = "0"
    $summaryMdFile = Join-Path $workTmp "step-summary.md"
    $metaFile = Join-Path $workTmp "report-meta.txt"

    if (Test-NonEmptyFile $jsonFile) {
        $summaryArgs = New-Object System.Collections.Generic.List[string]
        [void]$summaryArgs.Add("summary")
        [void]$summaryArgs.Add("--input"); [void]$summaryArgs.Add($jsonFile)
        [void]$summaryArgs.Add("--mode"); [void]$summaryArgs.Add($mode)
        [void]$summaryArgs.Add($FlagOutputFile); [void]$summaryArgs.Add($summaryMdFile)
        [void]$summaryArgs.Add("--findings-count-file"); [void]$summaryArgs.Add($metaFile)
        [void]$summaryArgs.Add("--exit-code"); [void]$summaryArgs.Add([string]$rawExitCode)
        [void]$summaryArgs.Add("--analysis"); [void]$summaryArgs.Add($analysisRaw)
        if ($advisory) { [void]$summaryArgs.Add("--advisory") }
        if ($emittedSarif) { [void]$summaryArgs.Add("--sarif-file"); [void]$summaryArgs.Add($emittedSarif) }
        if ($emittedHtml) { [void]$summaryArgs.Add("--html-file"); [void]$summaryArgs.Add($emittedHtml) }

        $summaryRes = Invoke-NativeCapture -Executable $reforgeBin -Arguments $summaryArgs.ToArray()
        if ($summaryRes.ExitCode -eq 0 -and (Test-Path -LiteralPath $metaFile -PathType Leaf)) {
            $validReport = $true
            $parsedCount = (Get-Content -LiteralPath $metaFile -Raw).Trim()
            if ($parsedCount) { $findingsCount = $parsedCount }
        } elseif ($summaryRes.Output) {
            Write-WarningNote "reforge summary failed: $($summaryRes.Output)"
        }
    }

    if ($stepSummaryEnabled -and $env:GITHUB_STEP_SUMMARY) {
        Ensure-ParentDirectory $env:GITHUB_STEP_SUMMARY
        $bt = [string][char]96
        $md = if (Test-NonEmptyFile $summaryMdFile) {
            Get-Content -LiteralPath $summaryMdFile -Raw
        } else {
            "## Reforge (${bt}${mode}${bt})`n`n- **Status:** ${bt}ERROR${bt}`n- **Exit code:** ${bt}${rawExitCode}${bt}`n- **Note:** Reforge exited before writing a valid JSON report.`n`n"
        }
        [System.IO.File]::AppendAllText($env:GITHUB_STEP_SUMMARY, $md, $utf8NoBom)
    }

    $emittedJson = if ($validReport -and (Test-Path -LiteralPath $jsonFile -PathType Leaf)) { $jsonFile } else { "" }
    Write-GitHubOutput "exit-code" ([string]$rawExitCode)
    Write-GitHubOutput "findings-count" $findingsCount
    Write-GitHubOutput "json-file" $emittedJson
    Write-GitHubOutput "sarif-file" $emittedSarif
    Write-GitHubOutput "html-file" $emittedHtml
    Write-GitHubOutput "binary-path" $reforgeBin

    if ($rawExitCode -ne 0) {
        if ($rawExitCode -eq 1 -and $advisory -and $validReport) {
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
