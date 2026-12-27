# Native PowerShell Stop hook for Antigravity (agy) and Claude Code / DeepSeek Harness (claude).
# Compatible with Windows PowerShell 5.1 and PowerShell 7+.
#
# Usage:
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File hooks/reforge-stop.ps1 [-Agent auto|agy|claude]
#
# Behavior:
#   - Auto-detects agent protocol from stdin JSON payload when -Agent auto (default):
#       * Antigravity (`agy`): camelCase fields `continuationActive`/`terminationReason`/`hookEventName`,
#         emits strict protojson `{}` (fail-open/pass) or `{"decision":"continue","reason":"..."}`.
#       * Claude Code (`claude`): snake_case field `stop_hook_active`,
#         emits nothing (fail-open/pass) or `{"decision":"block","reason":"..."}`.
#   - Guards against infinite loops (`continuationActive`, `terminationReason != "NO_TOOL_CALL"`, `stop_hook_active`).
#   - Runs a single `git status --porcelain` check and skips when `reforge`/`git` is absent or tree is clean.
#   - Distinguishes genuine `reforge check` finding failures (exit 1 + "reforge check: FAIL")
#     from CLI usage/config/IO/exec errors (fails open with a stderr diagnostic).

[CmdletBinding()]
param(
    [ValidateSet("auto", "agy", "claude")]
    [string]$Agent = "auto"
)

$ErrorActionPreference = "Stop"

try {
    $utf8NoBom = [System.Text.UTF8Encoding]::new($false)
    [Console]::InputEncoding = $utf8NoBom
    [Console]::OutputEncoding = $utf8NoBom
} catch {}

function Exit-FailOpen {
    param([string]$ResolvedAgent)
    if ($ResolvedAgent -eq "agy") {
        [Console]::Out.WriteLine("{}")
    }
    exit 0
}

function Test-JsonProperty {
    param([object]$Obj, [string]$Name)
    if ($null -eq $Obj -or $null -eq $Obj.PSObject) { return $false }
    return ($null -ne $Obj.PSObject.Properties[$Name])
}

function Test-TruthyFlag {
    param([object]$Value)
    if ($null -eq $Value) { return $false }
    if ($Value -is [bool]) { return $Value }
    return ([string]$Value).Trim().ToLowerInvariant() -eq "true"
}

$payload = ""
if ([Console]::IsInputRedirected) {
    try {
        $payload = [Console]::In.ReadToEnd()
    } catch {
        $payload = ""
    }
}
if ($null -eq $payload) { $payload = "" }
if ($payload.Length -gt 0 -and $payload[0] -eq [char]0xFEFF) {
    $payload = $payload.Substring(1)
}
$trimmedPayload = $payload.Trim()

$data = $null
$jsonValid = $false
if ($trimmedPayload.Length -gt 0) {
    try {
        $parsed = $trimmedPayload | ConvertFrom-Json
        if ($null -ne $parsed -and -not ($parsed -is [System.Array]) -and ($parsed -is [PSCustomObject] -or $parsed -is [hashtable])) {
            $data = $parsed
            $jsonValid = $true
        }
    } catch {
        $jsonValid = $false
    }
}

$resolvedAgent = $Agent
if ($resolvedAgent -eq "auto") {
    if ($jsonValid -and ((Test-JsonProperty $data "continuationActive") -or (Test-JsonProperty $data "terminationReason") -or (Test-JsonProperty $data "hookEventName"))) {
        $resolvedAgent = "agy"
    } elseif ($jsonValid -and (Test-JsonProperty $data "stop_hook_active")) {
        $resolvedAgent = "claude"
    } elseif ($jsonValid) {
        $resolvedAgent = "claude"
    } else {
        Exit-FailOpen "claude"
    }
}

$targetDir = ""
if ($resolvedAgent -eq "agy") {
    if (-not $jsonValid) { Exit-FailOpen "agy" }
    if ((Test-JsonProperty $data "continuationActive") -and (Test-TruthyFlag $data.continuationActive)) {
        Exit-FailOpen "agy"
    }
    $termReason = if (Test-JsonProperty $data "terminationReason") { [string]$data.terminationReason } else { "" }
    if ($termReason -ne "NO_TOOL_CALL") {
        Exit-FailOpen "agy"
    }
    $targetDir = if (Test-JsonProperty $data "cwd") { [string]$data.cwd } else { "" }
    if ([string]::IsNullOrWhiteSpace($targetDir) -or -not (Test-Path -LiteralPath $targetDir -PathType Container)) {
        Exit-FailOpen "agy"
    }
} else {
    if ($trimmedPayload.Length -gt 0 -and -not $jsonValid) {
        Exit-FailOpen "claude"
    }
    if ($jsonValid) {
        if ((Test-JsonProperty $data "stop_hook_active") -and (Test-TruthyFlag $data.stop_hook_active)) {
            Exit-FailOpen "claude"
        }
        $cwdVal = if (Test-JsonProperty $data "cwd") { [string]$data.cwd } else { "" }
        if (-not [string]::IsNullOrWhiteSpace($cwdVal)) {
            if (-not (Test-Path -LiteralPath $cwdVal -PathType Container)) {
                Exit-FailOpen "claude"
            }
            $targetDir = $cwdVal
        } else {
            $targetDir = "."
        }
    } else {
        $targetDir = "."
    }
}

$reforgeCmd = Get-Command reforge -ErrorAction SilentlyContinue
$gitCmd = Get-Command git -ErrorAction SilentlyContinue
if (-not $reforgeCmd -or -not $gitCmd) {
    Exit-FailOpen $resolvedAgent
}

$prevEap = $ErrorActionPreference
$ErrorActionPreference = "Continue"
try {
    $dirtyOutput = & $gitCmd.Source -C $targetDir status --porcelain 2>$null
    $gitExit = $LASTEXITCODE
} finally {
    $ErrorActionPreference = $prevEap
}
if ($gitExit -ne 0) {
    Exit-FailOpen $resolvedAgent
}
$dirtyText = ($dirtyOutput | Out-String).Trim()
if ([string]::IsNullOrWhiteSpace($dirtyText)) {
    Exit-FailOpen $resolvedAgent
}

$ErrorActionPreference = "Continue"
try {
    $rawCheck = & $reforgeCmd.Source check $targetDir 2>&1
    $checkExit = $LASTEXITCODE
} finally {
    $ErrorActionPreference = $prevEap
}

if ($checkExit -eq 0) {
    Exit-FailOpen $resolvedAgent
}

if ($checkExit -eq 2 -or $checkExit -ge 126) {
    [Console]::Error.WriteLine("reforge stop hook: ignoring CLI usage/exec error (exit $checkExit)")
    Exit-FailOpen $resolvedAgent
}

$checkLines = New-Object System.Collections.Generic.List[string]
foreach ($item in @($rawCheck)) {
    if ($null -eq $item) { continue }
    $text = if ($item -is [System.Management.Automation.ErrorRecord]) { $item.ToString() } else { [string]$item }
    foreach ($splitLine in ($text -split "\r?\n")) {
        [void]$checkLines.Add($splitLine)
    }
}
$checkText = $checkLines -join "`n"

if ($checkExit -ne 1 -or ($checkText -notmatch 'reforge check: FAIL')) {
    [Console]::Error.WriteLine("reforge stop hook: skipping non-finding CLI error (exit $checkExit)")
    Exit-FailOpen $resolvedAgent
}

$summaryLines = New-Object System.Collections.Generic.List[string]
$maxLines = [Math]::Min(25, $checkLines.Count)
for ($idx = 0; $idx -lt $maxLines; $idx++) {
    [void]$summaryLines.Add($checkLines[$idx])
}
if ($checkLines.Count -gt 25) {
    [void]$summaryLines.Add('... (truncated; run `reforge check` for full output)')
}
$summary = $summaryLines -join "`n"

$reason = "Reforge diff check failed. Address the structural or anti-gaming findings below before finishing (do not add bare waivers, weaken reforge.toml, or weaken tests):`n$summary"
$decision = if ($resolvedAgent -eq "agy") { "continue" } else { "block" }

$resultJson = ([ordered]@{
    decision = $decision
    reason   = $reason
} | ConvertTo-Json -Compress)

[Console]::Out.WriteLine($resultJson)
exit 0
