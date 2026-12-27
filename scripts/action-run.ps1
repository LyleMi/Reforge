# Reforge GitHub Action runner for Windows (PowerShell 5.1 and PowerShell 7+ compatible).
# All inputs are consumed exclusively from environment variables to prevent
# expression/shell injection.

$ErrorActionPreference = "Stop"

$utf8NoBom = [System.Text.UTF8Encoding]::new($false)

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
    if (-not $env:GITHUB_OUTPUT) {
        return
    }
    $clean = if ($null -eq $Value) { "" } else { ($Value -replace "[\r\n]", "") }
    $parent = Split-Path -Parent $env:GITHUB_OUTPUT
    if ($parent -and -not (Test-Path $parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    [System.IO.File]::AppendAllText($env:GITHUB_OUTPUT, "${Key}=${clean}`n", $utf8NoBom)
}

function Split-ExtraArgs {
    param([string]$Raw)
    $result = New-Object System.Collections.Generic.List[string]
    if ([string]::IsNullOrWhiteSpace($Raw)) {
        return ,@()
    }
    $state = "normal" # normal | single | double
    $token = New-Object System.Text.StringBuilder
    $hasToken = $false
    $len = $Raw.Length
    for ($i = 0; $i -lt $len; $i++) {
        $ch = $Raw[$i]
        if ($state -eq "normal") {
            if ([char]::IsWhiteSpace($ch)) {
                if ($hasToken) {
                    [void]$result.Add($token.ToString())
                    [void]$token.Clear()
                    $hasToken = $false
                }
            } elseif ($ch -eq "'") {
                $state = "single"
                $hasToken = $true
            } elseif ($ch -eq '"') {
                $state = "double"
                $hasToken = $true
            } elseif ($ch -eq '\' -and ($i + 1) -lt $len -and ($Raw[$i + 1] -eq '"' -or $Raw[$i + 1] -eq "'" -or $Raw[$i + 1] -eq ' ')) {
                $i++
                [void]$token.Append($Raw[$i])
                $hasToken = $true
            } else {
                [void]$token.Append($ch)
                $hasToken = $true
            }
        } elseif ($state -eq "single") {
            if ($ch -eq "'") {
                $state = "normal"
            } else {
                [void]$token.Append($ch)
            }
        } else {
            if ($ch -eq '"') {
                $state = "normal"
            } elseif ($ch -eq '\' -and ($i + 1) -lt $len -and ($Raw[$i + 1] -eq '"' -or $Raw[$i + 1] -eq '\')) {
                $i++
                [void]$token.Append($Raw[$i])
            } else {
                [void]$token.Append($ch)
            }
        }
    }
    if ($state -ne "normal") {
        Fail-Action "Unterminated quote in extra-args"
    }
    if ($hasToken) {
        [void]$result.Add($token.ToString())
    }
    return ,($result.ToArray())
}

function Split-GateRules {
    param([string]$Raw)
    if ([string]::IsNullOrWhiteSpace($Raw)) {
        return ,@()
    }
    $parts = @($Raw -split '[,\s]+' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    return ,$parts
}

function Test-ExtraArgsHasFlag {
    param(
        [string[]]$ExtraArgs,
        [string]$Flag
    )
    foreach ($arg in @($ExtraArgs)) {
        if ($arg -eq $Flag -or $arg.StartsWith("${Flag}=")) {
            return $true
        }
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
        $code = $LASTEXITCODE
        return @{
            ExitCode = $code
            Output   = ($output | Out-String).Trim()
        }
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
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    } catch {
        # Ignore on runtimes where OS handles TLS policy.
    }
    Invoke-WebRequest -UseBasicParsing -Uri $Uri -OutFile $OutFile
}

function Format-MdCell {
    param([object]$Value)
    $text = if ($null -eq $Value) { "" } else { [string]$Value }
    $text = ($text -replace "\r\n|\r|\n", " ")
    $text = $text.Replace("|", "\|").Replace([string][char]96, "'")
    if ($text.Length -gt 180) {
        $text = $text.Substring(0, 177) + "..."
    }
    return $text
}

function Format-CheckLocation {
    param([object]$Loc)
    if ($null -eq $Loc) { return "-" }
    $p = [string]$Loc.path
    if ($null -ne $Loc.line) {
        return "${p}:$($Loc.line)"
    }
    return $p
}

function Get-IssueLocation {
    param([object]$Issue)
    foreach ($ev in @($Issue.evidence)) {
        if ($null -eq $ev) { continue }
        $locs = @($ev.locations)
        if ($locs.Count -gt 0 -and $null -ne $locs[0]) {
            return Format-CheckLocation $locs[0]
        }
        if ($null -ne $ev.witness -and $null -ne $ev.witness.source -and $ev.witness.source.path) {
            return Format-CheckLocation $ev.witness.source
        }
    }
    $subj = $Issue.subject
    if ($null -ne $subj) {
        if ($null -ne $subj.entity -and $subj.entity.path) {
            return [string]$subj.entity.path
        }
        $members = @($subj.members)
        if ($members.Count -gt 0 -and $null -ne $members[0] -and $members[0].path) {
            if ($members.Count -gt 1) {
                return "$($members[0].path) (+$($members.Count - 1))"
            }
            return [string]$members[0].path
        }
        if ($subj.kind) {
            return [string]$subj.kind
        }
    }
    return "-"
}

# ---------- 1. Read & validate inputs ----------

$mode = if ($env:INPUT_MODE) { $env:INPUT_MODE.Trim().ToLowerInvariant() } else { "check" }
if (-not $mode) { $mode = "check" }
if ($mode -ne "check" -and $mode -ne "analyze") {
    Fail-Action "Unsupported mode '$mode' (expected 'check' or 'analyze')"
}

$version = if ($env:INPUT_VERSION) { $env:INPUT_VERSION.Trim() } else { "v0.4.0" }
if (-not $version) { $version = "v0.4.0" }

$targetPath = if ($env:INPUT_PATH) { $env:INPUT_PATH } else { "." }
if (-not $targetPath) { $targetPath = "." }

$configPath = if ($env:INPUT_CONFIG) { $env:INPUT_CONFIG.Trim() } else { "" }
$diffRange = if ($env:INPUT_DIFF) { $env:INPUT_DIFF.Trim() } else { "" }

$analysisRaw = if ($env:INPUT_ANALYSIS) { $env:INPUT_ANALYSIS.Trim().ToLowerInvariant() } else { "codebase" }
if (-not $analysisRaw) { $analysisRaw = "codebase" }
if ($analysisRaw -notin @("codebase", "dataflow", "both")) {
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

if ($mode -eq "check") {
    if ($gateMode -or @($gateRules).Count -gt 0) {
        Fail-Action "'gate' and 'gate-rules' are only supported when mode is 'analyze'"
    }
    if ($sarifFile -or $htmlFile) {
        Fail-Action "'sarif-file' and 'html-file' are only supported when mode is 'analyze'"
    }
} else {
    if (@($gateRules).Count -gt 0 -and -not $gateMode) {
        Fail-Action "'gate-rules' requires 'gate' ('new' or 'all')"
    }
    if ($gateMode -eq "new" -and -not $baselinePath) {
        Fail-Action "'gate: new' requires 'baseline'"
    }
    if ($allowConfigChanges) {
        Write-WarningNote "'allow-config-changes' only applies in 'check' mode and is ignored in 'analyze' mode"
    }
    if ($diffRange) {
        Write-WarningNote "'diff' only applies in 'check' mode and is ignored in 'analyze' mode"
    }
}

# ---------- 2. Prepare temp dirs & default JSON path ----------

$baseTmp = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [System.IO.Path]::GetTempPath() }
if (-not (Test-Path $baseTmp)) {
    New-Item -ItemType Directory -Force -Path $baseTmp | Out-Null
}

$workTmp = Join-Path $baseTmp ("reforge-action-work-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $workTmp | Out-Null

if (-not $jsonFile) {
    $outTmpDir = Join-Path $baseTmp ("reforge-action-out-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $outTmpDir | Out-Null
    $jsonFile = Join-Path $outTmpDir "reforge-${mode}.json"
}

try {
    # ---------- 3. Resolve or download & verify reforge binary ----------

    $reforgeBin = ""
    if ($binaryInput) {
        if (-not (Test-Path -LiteralPath $binaryInput -PathType Leaf)) {
            Fail-Action "binary-path does not exist: $binaryInput"
        }
        $resolved = (Resolve-Path -LiteralPath $binaryInput).Path
        $verRes = Invoke-NativeCapture -Executable $resolved -Arguments @("--version")
        if ($verRes.ExitCode -ne 0 -or $verRes.Output -notmatch '^reforge\s+') {
            Fail-Action "binary-path '$resolved' reported unexpected version: '$($verRes.Output)'"
        }
        Write-Host "Using local reforge binary: $resolved ($($verRes.Output))"
        $reforgeBin = $resolved
    } else {
        if (-not [System.Environment]::Is64BitOperatingSystem) {
            Fail-Action "Windows releases currently require x86_64"
        }
        $tag = $version
        if ($tag.ToLowerInvariant() -eq "latest") {
            if ($env:REFORGE_LATEST_VERSION) {
                $tag = $env:REFORGE_LATEST_VERSION.Trim()
            } else {
                try {
                    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
                } catch {}
                $headers = @{
                    "User-Agent" = "reforge-github-action"
                    "Accept"     = "application/vnd.github+json"
                }
                if ($env:GITHUB_TOKEN) {
                    $headers["Authorization"] = "Bearer $($env:GITHUB_TOKEN)"
                }
                $releaseInfo = Invoke-RestMethod -Headers $headers -Uri "https://api.github.com/repos/$repository/releases/latest"
                $tag = [string]$releaseInfo.tag_name
            }
        }
        if ($tag -notmatch '^v[0-9][0-9A-Za-z._-]*$') {
            Fail-Action "Invalid release tag '$tag' (expected format like 'v0.4.0')"
        }

        $asset = "reforge-windows-x86_64.zip"
        $downloadBase = if ($releaseBaseUrl) { $releaseBaseUrl } else { "https://github.com/$repository/releases/download" }
        $archivePath = Join-Path $workTmp $asset
        $sumsPath = Join-Path $workTmp "SHA256SUMS"

        Write-Host "Downloading $asset ($tag) from $downloadBase/$tag..."
        Download-Asset -Uri "$downloadBase/$tag/$asset" -OutFile $archivePath
        Download-Asset -Uri "$downloadBase/$tag/SHA256SUMS" -OutFile $sumsPath

        $escapedAsset = [regex]::Escape($asset)
        $expected = ""
        foreach ($line in @(Get-Content -LiteralPath $sumsPath)) {
            if ($line -match ("^\s*([0-9a-fA-F]{64})\s+\*?" + $escapedAsset + "\s*$")) {
                $expected = $Matches[1].ToLowerInvariant()
                break
            }
        }
        if (-not $expected) {
            Fail-Action "Valid SHA-256 checksum entry missing for $asset in SHA256SUMS"
        }
        $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $archivePath).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            Fail-Action "SHA-256 verification failed for ${asset}: expected $expected, got $actual"
        }
        Write-Host "Verified SHA-256 checksum for $asset"

        $unpacked = Join-Path $workTmp "unpacked"
        Expand-Archive -LiteralPath $archivePath -DestinationPath $unpacked -Force
        $extractedBin = Join-Path $unpacked "reforge.exe"
        if (-not (Test-Path -LiteralPath $extractedBin -PathType Leaf)) {
            Fail-Action "Release archive $asset does not contain reforge.exe"
        }

        $expectedVersion = $tag.Substring(1)
        $verRes = Invoke-NativeCapture -Executable $extractedBin -Arguments @("--version")
        if ($verRes.ExitCode -ne 0 -or $verRes.Output -ne "reforge $expectedVersion") {
            Fail-Action "Downloaded binary reports '$($verRes.Output)', expected 'reforge $expectedVersion'"
        }

        $installDir = Join-Path $baseTmp ("reforge-action-bin-" + [guid]::NewGuid().ToString("N"))
        New-Item -ItemType Directory -Force -Path $installDir | Out-Null
        $installedBin = Join-Path $installDir "reforge.exe"
        Copy-Item -LiteralPath $extractedBin -Destination $installedBin -Force
        Write-Host "Verified $($verRes.Output) at $installedBin"
        $reforgeBin = $installedBin
    }

    # ---------- 4. Resolve check diff strategy ----------

    $resolvedDiff = ""
    $resolvedStaged = $false

    if ($mode -eq "check") {
        if ($diffRange) {
            $resolvedDiff = $diffRange
        } elseif (-not (Test-ExtraArgsHasFlag $extraArgs "--diff") `
            -and -not (Test-ExtraArgsHasFlag $extraArgs "--staged") `
            -and -not (Test-ExtraArgsHasFlag $extraArgs "--files")) {

            $gitCmd = Get-Command git -ErrorAction SilentlyContinue
            $gitDir = $targetPath
            if (Test-Path -LiteralPath $gitDir -PathType Leaf) {
                $gitDir = Split-Path -Parent $gitDir
            }
            if ($gitCmd -and (Test-Path -LiteralPath $gitDir -PathType Container)) {
                $topCheck = Invoke-NativeCapture -Executable $gitCmd.Source -Arguments @("-C", $gitDir, "rev-parse", "--show-toplevel")
                if ($topCheck.ExitCode -eq 0) {
                    $prBase = if ($env:REFORGE_PR_BASE_SHA) { $env:REFORGE_PR_BASE_SHA.Trim() } else { "" }
                    if (-not $prBase -and $env:GITHUB_EVENT_NAME -in @("pull_request", "pull_request_target") -and $env:GITHUB_EVENT_PATH -and (Test-Path -LiteralPath $env:GITHUB_EVENT_PATH -PathType Leaf)) {
                        try {
                            $evt = Get-Content -LiteralPath $env:GITHUB_EVENT_PATH -Raw | ConvertFrom-Json
                            if ($null -ne $evt.pull_request -and $null -ne $evt.pull_request.base -and $evt.pull_request.base.sha) {
                                $prBase = ([string]$evt.pull_request.base.sha).Trim()
                            }
                        } catch {}
                    }

                    $usedPrDiff = $false
                    if ($prBase -and $prBase -ne ("0" * 40)) {
                        $catRes = Invoke-NativeCapture -Executable $gitCmd.Source -Arguments @("-C", $gitDir, "cat-file", "-e", "${prBase}^{commit}")
                        if ($catRes.ExitCode -eq 0) {
                            $mbRes = Invoke-NativeCapture -Executable $gitCmd.Source -Arguments @("-C", $gitDir, "merge-base", $prBase, "HEAD")
                            if ($mbRes.ExitCode -eq 0) {
                                $resolvedDiff = "${prBase}...HEAD"
                                Write-Host "Auto-computed pull request diff range: $resolvedDiff"
                            } else {
                                $resolvedDiff = "${prBase}..HEAD"
                                Write-Host "Auto-computed pull request diff range (no merge-base): $resolvedDiff"
                            }
                            $usedPrDiff = $true
                        } else {
                            Write-WarningNote "PR base commit $prBase is unavailable in local git history (tip: use actions/checkout with fetch-depth: 0); falling back to staged/working-tree scope."
                        }
                    }

                    if (-not $usedPrDiff) {
                        $headRes = Invoke-NativeCapture -Executable $gitCmd.Source -Arguments @("-C", $gitDir, "rev-parse", "--verify", "-q", "HEAD")
                        if ($headRes.ExitCode -ne 0) {
                            $stagedRes = Invoke-NativeCapture -Executable $gitCmd.Source -Arguments @("-C", $gitDir, "diff", "--cached", "--quiet")
                            if ($stagedRes.ExitCode -ne 0) {
                                $resolvedStaged = $true
                                Write-Host "No HEAD commit found; falling back to --staged scope."
                            }
                        }
                    }
                }
            }
        }
    }

    # ---------- 5. Execute reforge ----------

    $jsonParent = Split-Path -Parent $jsonFile
    if ($jsonParent -and -not (Test-Path -LiteralPath $jsonParent)) {
        New-Item -ItemType Directory -Force -Path $jsonParent | Out-Null
    }

    $rawExitCode = 0
    $emittedSarif = ""
    $emittedHtml = ""

    if ($mode -eq "check") {
        $cmdArgs = New-Object System.Collections.Generic.List[string]
        [void]$cmdArgs.Add("check")
        [void]$cmdArgs.Add($targetPath)
        if (-not (Test-ExtraArgsHasFlag $extraArgs "--reproducible")) {
            [void]$cmdArgs.Add("--reproducible")
        }
        if ($configPath) {
            [void]$cmdArgs.Add("--config")
            [void]$cmdArgs.Add($configPath)
        }
        if ($resolvedDiff) {
            [void]$cmdArgs.Add("--diff")
            [void]$cmdArgs.Add($resolvedDiff)
        } elseif ($resolvedStaged) {
            [void]$cmdArgs.Add("--staged")
        }
        if ($analysisRaw -eq "dataflow") {
            [void]$cmdArgs.Add("--analysis")
            [void]$cmdArgs.Add("dataflow")
        } elseif ($analysisRaw -eq "both") {
            [void]$cmdArgs.Add("--analysis")
            [void]$cmdArgs.Add("codebase")
            [void]$cmdArgs.Add("--analysis")
            [void]$cmdArgs.Add("dataflow")
        }
        if ($baselinePath) {
            [void]$cmdArgs.Add("--baseline")
            [void]$cmdArgs.Add($baselinePath)
        }
        if ($allowConfigChanges) {
            [void]$cmdArgs.Add("--allow-config-changes")
        }
        [void]$cmdArgs.Add("--output")
        [void]$cmdArgs.Add("json")
        [void]$cmdArgs.Add("--output-file")
        [void]$cmdArgs.Add($jsonFile)
        foreach ($extra in @($extraArgs)) {
            [void]$cmdArgs.Add($extra)
        }

        Write-Host "Running: reforge check $targetPath"
        $rawExitCode = Invoke-NativeStreaming -Executable $reforgeBin -Arguments $cmdArgs.ToArray()
    } else {
        $baseArgs = New-Object System.Collections.Generic.List[string]
        [void]$baseArgs.Add("analyze")
        [void]$baseArgs.Add($targetPath)
        if (-not (Test-ExtraArgsHasFlag $extraArgs "--reproducible")) {
            [void]$baseArgs.Add("--reproducible")
        }
        if ($configPath) {
            [void]$baseArgs.Add("--config")
            [void]$baseArgs.Add($configPath)
        }
        switch ($analysisRaw) {
            "codebase" {
                [void]$baseArgs.Add("--analysis")
                [void]$baseArgs.Add("codebase")
            }
            "dataflow" {
                [void]$baseArgs.Add("--analysis")
                [void]$baseArgs.Add("dataflow")
            }
            "both" {
                [void]$baseArgs.Add("--analysis")
                [void]$baseArgs.Add("codebase")
                [void]$baseArgs.Add("--analysis")
                [void]$baseArgs.Add("dataflow")
            }
        }
        if ($baselinePath) {
            [void]$baseArgs.Add("--baseline")
            [void]$baseArgs.Add($baselinePath)
        }
        foreach ($extra in @($extraArgs)) {
            [void]$baseArgs.Add($extra)
        }

        $jsonArgs = New-Object System.Collections.Generic.List[string]
        foreach ($item in $baseArgs) { [void]$jsonArgs.Add($item) }
        [void]$jsonArgs.Add("--output")
        [void]$jsonArgs.Add("json")
        [void]$jsonArgs.Add("--output-file")
        [void]$jsonArgs.Add($jsonFile)
        if ($gateMode) {
            [void]$jsonArgs.Add("--gate")
            [void]$jsonArgs.Add($gateMode)
        }
        foreach ($ruleId in @($gateRules)) {
            [void]$jsonArgs.Add("--gate-rule")
            [void]$jsonArgs.Add($ruleId)
        }

        Write-Host "Running: reforge analyze $targetPath (analysis=$analysisRaw)"
        $rawExitCode = Invoke-NativeStreaming -Executable $reforgeBin -Arguments $jsonArgs.ToArray()

        if ((Test-Path -LiteralPath $jsonFile -PathType Leaf) -and (Get-Item -LiteralPath $jsonFile).Length -gt 0) {
            if ($sarifFile) {
                $sarifParent = Split-Path -Parent $sarifFile
                if ($sarifParent -and -not (Test-Path -LiteralPath $sarifParent)) {
                    New-Item -ItemType Directory -Force -Path $sarifParent | Out-Null
                }
                $sarifArgs = New-Object System.Collections.Generic.List[string]
                foreach ($item in $baseArgs) { [void]$sarifArgs.Add($item) }
                [void]$sarifArgs.Add("--output")
                [void]$sarifArgs.Add("sarif")
                [void]$sarifArgs.Add("--output-file")
                [void]$sarifArgs.Add($sarifFile)
                Write-Host "Writing SARIF report to $sarifFile"
                $sarifCode = Invoke-NativeStreaming -Executable $reforgeBin -Arguments $sarifArgs.ToArray()
                if ($sarifCode -ne 0) {
                    Fail-Action "Failed to generate SARIF report at $sarifFile (exit code $sarifCode)"
                }
                $emittedSarif = $sarifFile
            }
            if ($htmlFile) {
                $htmlParent = Split-Path -Parent $htmlFile
                if ($htmlParent -and -not (Test-Path -LiteralPath $htmlParent)) {
                    New-Item -ItemType Directory -Force -Path $htmlParent | Out-Null
                }
                $htmlArgs = New-Object System.Collections.Generic.List[string]
                foreach ($item in $baseArgs) { [void]$htmlArgs.Add($item) }
                [void]$htmlArgs.Add("--output")
                [void]$htmlArgs.Add("html")
                [void]$htmlArgs.Add("--output-file")
                [void]$htmlArgs.Add($htmlFile)
                Write-Host "Writing HTML report to $htmlFile"
                $htmlCode = Invoke-NativeStreaming -Executable $reforgeBin -Arguments $htmlArgs.ToArray()
                if ($htmlCode -ne 0) {
                    Fail-Action "Failed to generate HTML report at $htmlFile (exit code $htmlCode)"
                }
                $emittedHtml = $htmlFile
            }
        }
    }

    # ---------- 6. Parse report, print log summary, & build step summary ----------

    $validReport = $false
    $findingsCount = 0
    $summaryLines = New-Object System.Collections.Generic.List[string]
    $statusLabel = if ($rawExitCode -eq 0) { "PASS" } elseif ($advisory) { "FAIL (advisory)" } else { "FAIL" }

    if ((Test-Path -LiteralPath $jsonFile -PathType Leaf) -and (Get-Item -LiteralPath $jsonFile).Length -gt 0) {
        try {
            $data = Get-Content -LiteralPath $jsonFile -Raw | ConvertFrom-Json
            if ($mode -eq "check") {
                if ($null -ne $data.finding_count -and $null -ne $data.PSObject.Properties["findings"]) {
                    $validReport = $true
                    $findings = @($data.findings)
                    $findingsCount = [int]$data.finding_count
                    $scopeLabel = if ($data.scope) { [string]$data.scope } else { "unknown" }
                    $changedFiles = @($data.changed_files)
                    $skipped = if ($null -ne $data.skipped_preexisting) { [int]$data.skipped_preexisting } else { 0 }
                    $unknownBaseline = @()
                    if ($null -ne $data.PSObject.Properties["unknown_baseline"] -and $null -ne $data.unknown_baseline) {
                        $unknownBaseline = @($data.unknown_baseline)
                    }

                    Write-Host "Reforge check summary: status=$($data.status) scope=$scopeLabel changed_files=$($changedFiles.Count) findings=$findingsCount skipped_preexisting=$skipped"
                    $logLimit = [Math]::Min(10, $findings.Count)
                    for ($idx = 0; $idx -lt $logLimit; $idx++) {
                        $f = $findings[$idx]
                        $locs = @($f.changed_locations)
                        $locStr = if ($locs.Count -gt 0) { Format-CheckLocation $locs[0] } else { "-" }
                        $msgText = if ($f.message) { [string]$f.message } else { [string]$f.title }
                        Write-Host ("  {0}. [{1}] {2} - {3}" -f ($idx + 1), $f.rule, $locStr, $msgText)
                    }

                    [void]$summaryLines.Add('## Reforge (`check`)')
                    [void]$summaryLines.Add("")
                    [void]$summaryLines.Add("- **Status:** ``$statusLabel`` (report status: ``$($data.status)``)")
                    [void]$summaryLines.Add("- **Exit code:** ``$rawExitCode``")
                    [void]$summaryLines.Add("- **Scope:** ``$(Format-MdCell $scopeLabel)`` ($($changedFiles.Count) changed file(s), $skipped preexisting skipped)")
                    [void]$summaryLines.Add("- **Findings:** ``$findingsCount``")
                    if ($unknownBaseline.Count -gt 0) {
                        [void]$summaryLines.Add("- **Unknown baseline states:** ``$($unknownBaseline.Count)`` (fail-closed)")
                    }
                    [void]$summaryLines.Add("")

                    if ($findings.Count -gt 0) {
                        [void]$summaryLines.Add("### Top findings")
                        [void]$summaryLines.Add("")
                        [void]$summaryLines.Add("| Rule | Location | Message |")
                        [void]$summaryLines.Add("| --- | --- | --- |")
                        $limit = [Math]::Min(20, $findings.Count)
                        for ($idx = 0; $idx -lt $limit; $idx++) {
                            $f = $findings[$idx]
                            $locs = @($f.changed_locations)
                            $locStr = if ($locs.Count -gt 0) { Format-CheckLocation $locs[0] } else { "-" }
                            $msgText = if ($f.message) { [string]$f.message } else { [string]$f.title }
                            [void]$summaryLines.Add("| ``$(Format-MdCell $f.rule)`` | ``$(Format-MdCell $locStr)`` | $(Format-MdCell $msgText) |")
                        }
                        if ($findings.Count -gt 20) {
                            [void]$summaryLines.Add("")
                            [void]$summaryLines.Add("_Showing top 20 of $($findings.Count) findings._")
                        }
                        [void]$summaryLines.Add("")
                    }

                    if ($unknownBaseline.Count -gt 0) {
                        [void]$summaryLines.Add("### Unknown baseline states")
                        [void]$summaryLines.Add("")
                        $uLimit = [Math]::Min(10, $unknownBaseline.Count)
                        for ($idx = 0; $idx -lt $uLimit; $idx++) {
                            $entry = $unknownBaseline[$idx]
                            [void]$summaryLines.Add("- ``$(Format-MdCell $entry.issue_id)``: $(Format-MdCell $entry.reason)")
                        }
                        [void]$summaryLines.Add("")
                    }

                    [void]$summaryLines.Add("### Coverage receipt")
                    [void]$summaryLines.Add("")
                    [void]$summaryLines.Add('Diff-scoped `reforge check` evaluates repository rules over changed files plus anti-gaming guards (`config_tampering`, `test_weakening`, `coverage_regression`). Run with `mode: analyze` for full workspace language and rule coverage receipts.')
                    [void]$summaryLines.Add("")
                }
            } else {
                if ($null -ne $data.schema_version -and $null -ne $data.PSObject.Properties["issues"]) {
                    $validReport = $true
                    $issues = @($data.issues)
                    $findingsCount = if ($null -ne $data.summary -and $null -ne $data.summary.issue_count) { [int]$data.summary.issue_count } else { $issues.Count }
                    $scannedFiles = if ($null -ne $data.summary -and $null -ne $data.summary.scanned_files) { [int]$data.summary.scanned_files } else { 0 }
                    $suppCount = if ($null -ne $data.suppression -and $null -ne $data.suppression.evidence_count) { [int]$data.suppression.evidence_count } else { 0 }
                    $advisoryCnt = @($issues | Where-Object { $_.kind -eq "advisory" }).Count
                    $policyCnt = @($issues | Where-Object { $_.kind -eq "policy" }).Count

                    Write-Host "Reforge analyze summary: status=$statusLabel exit_code=$rawExitCode scanned_files=$scannedFiles issues=$findingsCount (advisory=$advisoryCnt, policy=$policyCnt) suppressions=$suppCount"
                    $logLimit = [Math]::Min(10, $issues.Count)
                    for ($idx = 0; $idx -lt $logLimit; $idx++) {
                        $issue = $issues[$idx]
                        $evs = @($issue.evidence)
                        $rule = if ($evs.Count -gt 0 -and $evs[0].rule) { [string]$evs[0].rule } else { [string]$issue.family }
                        $locStr = Get-IssueLocation $issue
                        Write-Host ("  {0}. [{1}] ({2}) {3} - {4}" -f ($idx + 1), $rule, $issue.kind, $locStr, $issue.title)
                    }

                    [void]$summaryLines.Add('## Reforge (`analyze`)')
                    [void]$summaryLines.Add("")
                    [void]$summaryLines.Add("- **Status:** ``$statusLabel``")
                    [void]$summaryLines.Add("- **Exit code:** ``$rawExitCode``")
                    [void]$summaryLines.Add("- **Analysis:** ``$(Format-MdCell $analysisRaw)``")
                    [void]$summaryLines.Add("- **Scanned files:** ``$scannedFiles``")
                    [void]$summaryLines.Add("- **Findings (Issues):** ``$findingsCount`` (``$advisoryCnt`` advisory, ``$policyCnt`` policy)")
                    [void]$summaryLines.Add("- **Suppressions:** ``$suppCount`` evidence item(s)")

                    if ($null -ne $data.PSObject.Properties["baseline_comparison"] -and $null -ne $data.baseline_comparison -and $null -ne $data.baseline_comparison.issues) {
                        $counts = @{ new = 0; updated = 0; unchanged = 0; absent = 0; unknown = 0 }
                        foreach ($prop in $data.baseline_comparison.issues.PSObject.Properties) {
                            $st = [string]$prop.Value.state
                            if ($counts.ContainsKey($st)) {
                                $counts[$st] = $counts[$st] + 1
                            }
                        }
                        [void]$summaryLines.Add("- **Baseline comparison:** ``$($counts.new)`` new, ``$($counts.updated)`` updated, ``$($counts.unchanged)`` unchanged, ``$($counts.absent)`` absent, ``$($counts.unknown)`` unknown")
                    }
                    [void]$summaryLines.Add("")

                    if ($null -ne $data.coverage) {
                        $covProps = @($data.coverage.PSObject.Properties | Sort-Object Name)
                        if ($covProps.Count -gt 0) {
                            [void]$summaryLines.Add("### Coverage receipts")
                            [void]$summaryLines.Add("")
                            [void]$summaryLines.Add("| Analysis | Status | Scanned files | Languages | Limitations |")
                            [void]$summaryLines.Add("| --- | --- | --- | --- | --- |")
                            foreach ($aProp in $covProps) {
                                $aName = $aProp.Name
                                $aCov = $aProp.Value
                                $aStatus = if ($aCov.status) { [string]$aCov.status } else { "unknown" }
                                $aFiles = if ($null -ne $aCov.scanned_files) { [int]$aCov.scanned_files } else { 0 }

                                $langParts = New-Object System.Collections.Generic.List[string]
                                $limTotals = @{}

                                if ($null -ne $aCov.limitations) {
                                    foreach ($lim in @($aCov.limitations)) {
                                        if ($lim.code) {
                                            $c = [string]$lim.code
                                            $v = [int]$lim.count
                                            if (-not $limTotals.ContainsKey($c) -or $v -gt $limTotals[$c]) { $limTotals[$c] = $v }
                                        }
                                    }
                                }
                                if ($null -ne $aCov.rules) {
                                    foreach ($rProp in $aCov.rules.PSObject.Properties) {
                                        if ($null -ne $rProp.Value.limitations) {
                                            foreach ($lim in @($rProp.Value.limitations)) {
                                                if ($lim.code) {
                                                    $c = [string]$lim.code
                                                    $v = [int]$lim.count
                                                    if (-not $limTotals.ContainsKey($c) -or $v -gt $limTotals[$c]) { $limTotals[$c] = $v }
                                                }
                                            }
                                        }
                                    }
                                }
                                if ($null -ne $aCov.languages) {
                                    foreach ($lProp in @($aCov.languages.PSObject.Properties | Sort-Object Name)) {
                                        $lCov = $lProp.Value
                                        $lStatus = if ($lCov.status) { [string]$lCov.status } else { "unknown" }
                                        $lFiles = if ($null -ne $lCov.files) { [int]$lCov.files } else { 0 }
                                        [void]$langParts.Add("``$(Format-MdCell $lProp.Name)`` ($(Format-MdCell $lStatus), $lFiles)")
                                        if ($null -ne $lCov.limitations) {
                                            foreach ($lim in @($lCov.limitations)) {
                                                if ($lim.code) {
                                                    $c = [string]$lim.code
                                                    $v = [int]$lim.count
                                                    if (-not $limTotals.ContainsKey($c) -or $v -gt $limTotals[$c]) { $limTotals[$c] = $v }
                                                }
                                            }
                                        }
                                    }
                                }

                                $langStr = if ($langParts.Count -gt 0) { $langParts -join ", " } else { "none" }
                                $limParts = New-Object System.Collections.Generic.List[string]
                                foreach ($k in @($limTotals.Keys | Sort-Object)) {
                                    [void]$limParts.Add("``$(Format-MdCell $k)`` ($($limTotals[$k]))")
                                }
                                $limStr = if ($limParts.Count -gt 0) { $limParts -join ", " } else { "none" }
                                [void]$summaryLines.Add("| ``$(Format-MdCell $aName)`` | ``$(Format-MdCell $aStatus)`` | $aFiles | $langStr | $limStr |")
                            }
                            [void]$summaryLines.Add("")
                        }
                    }

                    if ($issues.Count -gt 0) {
                        [void]$summaryLines.Add("### Top findings")
                        [void]$summaryLines.Add("")
                        [void]$summaryLines.Add("| Rule | Kind | Location | Message |")
                        [void]$summaryLines.Add("| --- | --- | --- | --- |")
                        $limit = [Math]::Min(20, $issues.Count)
                        for ($idx = 0; $idx -lt $limit; $idx++) {
                            $issue = $issues[$idx]
                            $evs = @($issue.evidence)
                            $rule = if ($evs.Count -gt 0 -and $evs[0].rule) { [string]$evs[0].rule } else { [string]$issue.family }
                            $locStr = Get-IssueLocation $issue
                            $msgText = if ($issue.title) { [string]$issue.title } elseif ($evs.Count -gt 0 -and $evs[0].message) { [string]$evs[0].message } else { "" }
                            [void]$summaryLines.Add("| ``$(Format-MdCell $rule)`` | ``$(Format-MdCell $issue.kind)`` | ``$(Format-MdCell $locStr)`` | $(Format-MdCell $msgText) |")
                        }
                        if ($issues.Count -gt 20) {
                            [void]$summaryLines.Add("")
                            [void]$summaryLines.Add("_Showing top 20 of $($issues.Count) findings._")
                        }
                        [void]$summaryLines.Add("")
                    }

                    [void]$summaryLines.Add("### Generated reports")
                    [void]$summaryLines.Add("")
                    [void]$summaryLines.Add("- JSON: ``$(Format-MdCell $jsonFile)``")
                    if ($emittedSarif) {
                        [void]$summaryLines.Add("- SARIF: ``$(Format-MdCell $emittedSarif)``")
                    }
                    if ($emittedHtml) {
                        [void]$summaryLines.Add("- HTML: ``$(Format-MdCell $emittedHtml)``")
                    }
                    [void]$summaryLines.Add("")
                }
            }
        } catch {
            Write-WarningNote "Failed to parse Reforge JSON report at ${jsonFile}: $($_.Exception.Message)"
        }
    }

    if ($stepSummaryEnabled -and $env:GITHUB_STEP_SUMMARY) {
        $sumParent = Split-Path -Parent $env:GITHUB_STEP_SUMMARY
        if ($sumParent -and -not (Test-Path -LiteralPath $sumParent)) {
            New-Item -ItemType Directory -Force -Path $sumParent | Out-Null
        }
        if ($summaryLines.Count -gt 0) {
            $md = ($summaryLines -join "`n") + "`n"
            [System.IO.File]::AppendAllText($env:GITHUB_STEP_SUMMARY, $md, $utf8NoBom)
        } else {
            $bt = [string][char]96
            $errMd = "## Reforge (${bt}${mode}${bt})`n`n- **Status:** ${bt}ERROR${bt}`n- **Exit code:** ${bt}${rawExitCode}${bt}`n- **Note:** Reforge exited before writing a valid JSON report.`n`n"
            [System.IO.File]::AppendAllText($env:GITHUB_STEP_SUMMARY, $errMd, $utf8NoBom)
        }
    }

    # ---------- 7. Emit GitHub Action outputs ----------

    $emittedJson = if ($validReport -and (Test-Path -LiteralPath $jsonFile -PathType Leaf)) { $jsonFile } else { "" }
    Write-GitHubOutput "exit-code" ([string]$rawExitCode)
    Write-GitHubOutput "findings-count" ([string]$findingsCount)
    Write-GitHubOutput "json-file" $emittedJson
    Write-GitHubOutput "sarif-file" $emittedSarif
    Write-GitHubOutput "html-file" $emittedHtml
    Write-GitHubOutput "binary-path" $reforgeBin

    # ---------- 8. Final exit decision (advisory vs fail-closed) ----------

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
