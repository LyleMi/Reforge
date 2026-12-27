# Markdown step summary & console rendering for Windows Reforge GitHub Action.

function Format-MdCell {
    param([object]$Value)
    $text = if ($null -eq $Value) { "" } else { [string]$Value }
    $text = ($text -replace "\r\n|\r|\n", " ").Replace("|", "\|").Replace([string][char]96, "'")
    if ($text.Length -gt 180) { return $text.Substring(0, 177) + "..." }
    return $text
}

function Format-CheckLocation {
    param([object]$Loc)
    if ($null -eq $Loc) { return "-" }
    $p = [string]$Loc.path
    if ($null -ne $Loc.line) { return "${p}:$($Loc.line)" }
    return $p
}

function Get-SubjectLocation {
    param([object]$Subj)
    if ($null -eq $Subj) { return "-" }
    if ($null -ne $Subj.entity -and $Subj.entity.path) { return [string]$Subj.entity.path }
    $members = @($Subj.members)
    if ($members.Count -gt 0 -and $null -ne $members[0] -and $members[0].path) {
        if ($members.Count -gt 1) { return "$($members[0].path) (+$($members.Count - 1))" }
        return [string]$members[0].path
    }
    if ($Subj.kind) { return [string]$Subj.kind }
    return "-"
}

function Get-IssueLocation {
    param([object]$Issue)
    foreach ($ev in @($Issue.evidence)) {
        if ($null -eq $ev) { continue }
        $locs = @($ev.locations)
        if ($locs.Count -gt 0 -and $null -ne $locs[0]) { return Format-CheckLocation $locs[0] }
        $src = if ($null -ne $ev.witness) { $ev.witness.source } else { $null }
        if ($null -ne $src -and $src.path) { return Format-CheckLocation $src }
    }
    return Get-SubjectLocation $Issue.subject
}

function Get-FirstChangedLocation {
    param([object]$Finding)
    $locs = @($Finding.changed_locations)
    if ($locs.Count -gt 0) { return Format-CheckLocation $locs[0] }
    return "-"
}

function Get-IssueRule {
    param([object]$Issue)
    $evs = @($Issue.evidence)
    if ($evs.Count -gt 0 -and $evs[0].rule) { return [string]$evs[0].rule }
    return [string]$Issue.family
}

function Merge-LimitationCounts {
    param([hashtable]$Totals, [object]$Items)
    foreach ($lim in @($Items)) {
        if ($null -eq $lim -or -not $lim.code) { continue }
        $code = [string]$lim.code
        $count = [int]$lim.count
        if (-not $Totals.ContainsKey($code) -or $count -gt $Totals[$code]) { $Totals[$code] = $count }
    }
}

function Collect-RuleLimitations {
    param([hashtable]$Totals, [object]$Rules)
    if ($null -eq $Rules) { return }
    foreach ($rProp in $Rules.PSObject.Properties) {
        Merge-LimitationCounts -Totals $Totals -Items $rProp.Value.limitations
    }
}

function Format-LanguageCells {
    param([object]$Languages, [hashtable]$LimTotals)
    if ($null -eq $Languages) { return "none" }
    $langParts = New-Object System.Collections.Generic.List[string]
    foreach ($lProp in @($Languages.PSObject.Properties | Sort-Object Name)) {
        $lCov = $lProp.Value
        $lStatus = if ($lCov.status) { [string]$lCov.status } else { "unknown" }
        $lFiles = if ($null -ne $lCov.files) { [int]$lCov.files } else { 0 }
        [void]$langParts.Add("``$(Format-MdCell $lProp.Name)`` ($(Format-MdCell $lStatus), $lFiles)")
        Merge-LimitationCounts -Totals $LimTotals -Items $lCov.limitations
    }
    if ($langParts.Count -gt 0) { return ($langParts -join ", ") }
    return "none"
}

function Format-CoverageRow {
    param([string]$AnalysisName, [object]$AnalysisCov)
    $aStatus = if ($AnalysisCov.status) { [string]$AnalysisCov.status } else { "unknown" }
    $aFiles = if ($null -ne $AnalysisCov.scanned_files) { [int]$AnalysisCov.scanned_files } else { 0 }
    $limTotals = @{}
    Merge-LimitationCounts -Totals $limTotals -Items $AnalysisCov.limitations
    Collect-RuleLimitations -Totals $limTotals -Rules $AnalysisCov.rules
    $langStr = Format-LanguageCells -Languages $AnalysisCov.languages -LimTotals $limTotals
    $limParts = @($limTotals.Keys | Sort-Object | ForEach-Object { "``$(Format-MdCell $_)`` ($($limTotals[$_]))" })
    $limStr = if ($limParts.Count -gt 0) { $limParts -join ", " } else { "none" }
    return "| ``$(Format-MdCell $AnalysisName)`` | ``$(Format-MdCell $aStatus)`` | $aFiles | $langStr | $limStr |"
}

function Add-CoverageTable {
    param([System.Collections.Generic.List[string]]$Lines, [object]$Coverage)
    if ($null -eq $Coverage) { return }
    $covProps = @($Coverage.PSObject.Properties | Sort-Object Name)
    if ($covProps.Count -eq 0) { return }

    [void]$Lines.Add("### Coverage receipts")
    [void]$Lines.Add("")
    [void]$Lines.Add("| Analysis | Status | Scanned files | Languages | Limitations |")
    [void]$Lines.Add("| --- | --- | --- | --- | --- |")
    foreach ($aProp in $covProps) {
        [void]$Lines.Add((Format-CoverageRow -AnalysisName $aProp.Name -AnalysisCov $aProp.Value))
    }
    [void]$Lines.Add("")
}

function Write-CheckConsoleLog {
    param([object[]]$Findings)
    $logLimit = [Math]::Min(10, $Findings.Count)
    for ($idx = 0; $idx -lt $logLimit; $idx++) {
        $f = $Findings[$idx]
        $msgText = if ($f.message) { [string]$f.message } else { [string]$f.title }
        Write-Host ("  {0}. [{1}] {2} - {3}" -f ($idx + 1), $f.rule, (Get-FirstChangedLocation $f), $msgText)
    }
}

function Add-CheckFindingsTable {
    param([System.Collections.Generic.List[string]]$Lines, [object[]]$Findings)
    if ($Findings.Count -eq 0) { return }
    [void]$Lines.Add("### Top findings")
    [void]$Lines.Add("")
    [void]$Lines.Add("| Rule | Location | Message |")
    [void]$Lines.Add("| --- | --- | --- |")
    $limit = [Math]::Min(20, $Findings.Count)
    for ($idx = 0; $idx -lt $limit; $idx++) {
        $f = $Findings[$idx]
        $msgText = if ($f.message) { [string]$f.message } else { [string]$f.title }
        [void]$Lines.Add("| ``$(Format-MdCell $f.rule)`` | ``$(Format-MdCell (Get-FirstChangedLocation $f))`` | $(Format-MdCell $msgText) |")
    }
    if ($Findings.Count -gt 20) {
        [void]$Lines.Add("")
        [void]$Lines.Add("_Showing top 20 of $($Findings.Count) findings._")
    }
    [void]$Lines.Add("")
}

function Add-UnknownBaselineSection {
    param([System.Collections.Generic.List[string]]$Lines, [object[]]$Entries)
    if ($Entries.Count -eq 0) { return }
    [void]$Lines.Add("### Unknown baseline states")
    [void]$Lines.Add("")
    $uLimit = [Math]::Min(10, $Entries.Count)
    for ($idx = 0; $idx -lt $uLimit; $idx++) {
        $entry = $Entries[$idx]
        [void]$Lines.Add("- ``$(Format-MdCell $entry.issue_id)``: $(Format-MdCell $entry.reason)")
    }
    [void]$Lines.Add("")
}

function Format-CheckReportSummary {
    param([object]$Data, [hashtable]$Ctx)
    $lines = New-Object System.Collections.Generic.List[string]
    if ($null -eq $Data.finding_count -or $null -eq $Data.PSObject.Properties["findings"]) {
        return @{ Valid = $false; FindingsCount = 0; Lines = $lines }
    }
    $findings = @($Data.findings)
    $findingsCount = [int]$Data.finding_count
    $scopeLabel = if ($Data.scope) { [string]$Data.scope } else { "unknown" }
    $changedFiles = @($Data.changed_files)
    $skipped = if ($null -ne $Data.skipped_preexisting) { [int]$Data.skipped_preexisting } else { 0 }
    $unknownBaseline = if ($null -ne $Data.PSObject.Properties["unknown_baseline"] -and $null -ne $Data.unknown_baseline) { @($Data.unknown_baseline) } else { @() }

    Write-Host "Reforge check summary: status=$($Data.status) scope=$scopeLabel changed_files=$($changedFiles.Count) findings=$findingsCount skipped_preexisting=$skipped"
    Write-CheckConsoleLog -Findings $findings

    [void]$lines.Add('## Reforge (`check`)')
    [void]$lines.Add("")
    [void]$lines.Add("- **Status:** ``$($Ctx.StatusLabel)`` (report status: ``$($Data.status)``)")
    [void]$lines.Add("- **Exit code:** ``$($Ctx.RawExitCode)``")
    [void]$lines.Add("- **Scope:** ``$(Format-MdCell $scopeLabel)`` ($($changedFiles.Count) changed file(s), $skipped preexisting skipped)")
    [void]$lines.Add("- **Findings:** ``$findingsCount``")
    if ($unknownBaseline.Count -gt 0) {
        [void]$lines.Add("- **Unknown baseline states:** ``$($unknownBaseline.Count)`` (fail-closed)")
    }
    [void]$lines.Add("")

    Add-CheckFindingsTable -Lines $lines -Findings $findings
    Add-UnknownBaselineSection -Lines $lines -Entries $unknownBaseline
    [void]$lines.Add("### Coverage receipt")
    [void]$lines.Add("")
    [void]$lines.Add('Diff-scoped `reforge check` evaluates repository rules over changed files plus anti-gaming guards (`config_tampering`, `test_weakening`, `coverage_regression`). Run with `mode: analyze` for full workspace language and rule coverage receipts.')
    [void]$lines.Add("")
    return @{ Valid = $true; FindingsCount = $findingsCount; Lines = $lines }
}

function Add-BaselineComparisonLine {
    param([System.Collections.Generic.List[string]]$Lines, [object]$Data)
    if ($null -eq $Data.PSObject.Properties["baseline_comparison"] -or $null -eq $Data.baseline_comparison -or $null -eq $Data.baseline_comparison.issues) {
        return
    }
    $counts = @{}
    foreach ($prop in $Data.baseline_comparison.issues.PSObject.Properties) {
        $st = [string]$prop.Value.state
        if ($st) { $counts[$st] = if ($counts.ContainsKey($st)) { $counts[$st] + 1 } else { 1 } }
    }
    if ($counts.Count -eq 0) { return }
    $parts = @($counts.Keys | Sort-Object | ForEach-Object { "``$($counts[$_])`` $_" })
    [void]$Lines.Add("- **Baseline comparison:** $($parts -join ', ')")
}

function Write-AnalyzeConsoleLog {
    param([object[]]$Issues)
    $logLimit = [Math]::Min(10, $Issues.Count)
    for ($idx = 0; $idx -lt $logLimit; $idx++) {
        $issue = $Issues[$idx]
        Write-Host ("  {0}. [{1}] ({2}) {3} - {4}" -f ($idx + 1), (Get-IssueRule $issue), $issue.kind, (Get-IssueLocation $issue), $issue.title)
    }
}

function Add-AnalyzeFindingsTable {
    param([System.Collections.Generic.List[string]]$Lines, [object[]]$Issues)
    if ($Issues.Count -eq 0) { return }
    [void]$Lines.Add("### Top findings")
    [void]$Lines.Add("")
    [void]$Lines.Add("| Rule | Kind | Location | Message |")
    [void]$Lines.Add("| --- | --- | --- | --- |")
    $limit = [Math]::Min(20, $Issues.Count)
    for ($idx = 0; $idx -lt $limit; $idx++) {
        $issue = $Issues[$idx]
        $evs = @($issue.evidence)
        $msgText = if ($issue.title) { [string]$issue.title } elseif ($evs.Count -gt 0 -and $evs[0].message) { [string]$evs[0].message } else { "" }
        [void]$Lines.Add("| ``$(Format-MdCell (Get-IssueRule $issue))`` | ``$(Format-MdCell $issue.kind)`` | ``$(Format-MdCell (Get-IssueLocation $issue))`` | $(Format-MdCell $msgText) |")
    }
    if ($Issues.Count -gt 20) {
        [void]$Lines.Add("")
        [void]$Lines.Add("_Showing top 20 of $($Issues.Count) findings._")
    }
    [void]$Lines.Add("")
}

function Format-AnalyzeReportSummary {
    param([object]$Data, [hashtable]$Ctx)
    $lines = New-Object System.Collections.Generic.List[string]
    if ($null -eq $Data.schema_version -or $null -eq $Data.PSObject.Properties["issues"]) {
        return @{ Valid = $false; FindingsCount = 0; Lines = $lines }
    }
    $issues = @($Data.issues)
    $findingsCount = if ($null -ne $Data.summary -and $null -ne $Data.summary.issue_count) { [int]$Data.summary.issue_count } else { $issues.Count }
    $scannedFiles = if ($null -ne $Data.summary -and $null -ne $Data.summary.scanned_files) { [int]$Data.summary.scanned_files } else { 0 }
    $suppCount = if ($null -ne $Data.suppression -and $null -ne $Data.suppression.evidence_count) { [int]$Data.suppression.evidence_count } else { 0 }
    $advisoryCnt = @($issues | Where-Object { $_.kind -eq "advisory" }).Count
    $policyCnt = @($issues | Where-Object { $_.kind -eq "policy" }).Count

    Write-Host "Reforge analyze summary: status=$($Ctx.StatusLabel) exit_code=$($Ctx.RawExitCode) scanned_files=$scannedFiles issues=$findingsCount (advisory=$advisoryCnt, policy=$policyCnt) suppressions=$suppCount"
    Write-AnalyzeConsoleLog -Issues $issues

    [void]$lines.Add('## Reforge (`analyze`)')
    [void]$lines.Add("")
    [void]$lines.Add("- **Status:** ``$($Ctx.StatusLabel)``")
    [void]$lines.Add("- **Exit code:** ``$($Ctx.RawExitCode)``")
    [void]$lines.Add("- **Analysis:** ``$(Format-MdCell $Ctx.AnalysisReq)``")
    [void]$lines.Add("- **Scanned files:** ``$scannedFiles``")
    [void]$lines.Add("- **Findings (Issues):** ``$findingsCount`` (``$advisoryCnt`` advisory, ``$policyCnt`` policy)")
    [void]$lines.Add("- **Suppressions:** ``$suppCount`` evidence item(s)")
    Add-BaselineComparisonLine -Lines $lines -Data $Data
    [void]$lines.Add("")
    Add-CoverageTable -Lines $lines -Coverage $Data.coverage
    Add-AnalyzeFindingsTable -Lines $lines -Issues $issues

    [void]$lines.Add("### Generated reports")
    [void]$lines.Add("")
    [void]$lines.Add("- JSON: ``$(Format-MdCell $Ctx.JsonPath)``")
    if ($Ctx.EmittedSarif) { [void]$lines.Add("- SARIF: ``$(Format-MdCell $Ctx.EmittedSarif)``") }
    if ($Ctx.EmittedHtml) { [void]$lines.Add("- HTML: ``$(Format-MdCell $Ctx.EmittedHtml)``") }
    [void]$lines.Add("")
    return @{ Valid = $true; FindingsCount = $findingsCount; Lines = $lines }
}
