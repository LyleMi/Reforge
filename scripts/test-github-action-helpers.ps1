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
        "STUB_INVOCATIONS_LOG", "STUB_FINDINGS", "STUB_EXIT_CODE", "STUB_BEHAVIOR"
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

