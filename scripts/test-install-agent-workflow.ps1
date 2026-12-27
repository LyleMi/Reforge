$ErrorActionPreference = "Stop"
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = (Resolve-Path (Join-Path $scriptDir "..")).Path
$workflowInstaller = Join-Path $scriptDir "install-agent-workflow.ps1"
$testRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("reforge-agent-workflow-test-" + [System.IO.Path]::GetRandomFileName())
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
$analyzeSkillRel = "skills\reforge-analyze\SKILL.md"
$agentsDocName = "AGENTS.md"
$claudeDocName = "CLAUDE.md"
$psExe = (Get-Process -Id $PID).Path

function Get-WorkspaceVersion([string]$CargoTomlPath) {
    if ($env:REFORGE_EXPECTED_VERSION) {
        return $env:REFORGE_EXPECTED_VERSION.Trim()
    }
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
$escapedVersion = [regex]::Escape($version)

function Assert-File([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "Expected file was not installed: $Path"
    }
}

function Assert-Missing([string]$Path) {
    if (Test-Path -LiteralPath $Path) {
        throw "Unexpected path was installed: $Path"
    }
}

function Assert-Contains([string]$Path, [string]$Pattern) {
    if ((Get-Content -LiteralPath $Path -Raw) -notmatch $Pattern) {
        throw "Expected file to match '$Pattern': $Path"
    }
}

function Assert-NotContains([string]$Path, [string]$Pattern) {
    if ((Get-Content -LiteralPath $Path -Raw) -match $Pattern) {
        throw "Unexpected match '$Pattern' in $Path"
    }
}

function Assert-ValidJson([string]$Path) {
    Assert-File $Path
    try {
        return (Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json)
    } catch {
        throw "Invalid JSON in ${Path}: $($_.Exception.Message)"
    }
}

function Assert-NoUtf8Bom([string]$Path) {
    Assert-File $Path
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) {
        throw "File unexpectedly starts with UTF-8 BOM: $Path"
    }
}

New-Item -ItemType Directory -Path $testRoot | Out-Null
try {
    $helpOutput = & $workflowInstaller -Help | Out-String
    if ($helpOutput -notmatch "Usage: scripts\\install-agent-workflow\.ps1 \[options\]") {
        throw "Installer help output is missing the usage line"
    }
    if ($helpOutput -notmatch "agy, dsh") {
        throw "Installer help output is missing agy/dsh targets"
    }

    # Validate repo manifests and native hook definitions
    $codexPlugin = Assert-ValidJson (Join-Path $repoRoot ".codex-plugin\plugin.json")
    $codexBundle = Assert-ValidJson (Join-Path $repoRoot ".codex-plugin\bundle.json")
    $claudePlugin = Assert-ValidJson (Join-Path $repoRoot ".claude-plugin\plugin.json")
    $claudeMarketplace = Assert-ValidJson (Join-Path $repoRoot ".claude-plugin\marketplace.json")
    $agyPlugin = Assert-ValidJson (Join-Path $repoRoot ".antigravity-plugin\plugin.json")
    $agyHooks = Assert-ValidJson (Join-Path $repoRoot "hooks.json")
    $claudeHooks = Assert-ValidJson (Join-Path $repoRoot "hooks\hooks.json")
    $dshHooks = Assert-ValidJson (Join-Path $repoRoot "hooks\dsh-hooks.json")

    if ($codexPlugin.version -ne $version) { throw "Codex plugin.json version mismatch (expected $version)" }
    if ($codexBundle.cli_version -ne $version -or $codexBundle.report_schema -ne 28) { throw "Codex bundle.json mismatch" }
    if ($claudePlugin.name -ne "reforge" -or $claudePlugin.version -ne $version) { throw "Claude plugin.json mismatch" }
    if ($claudeMarketplace.metadata.version -ne $version -or $claudeMarketplace.plugins[0].version -ne $version -or $claudeMarketplace.plugins[0].source -ne "./") {
        throw "Claude marketplace.json mismatch"
    }
    if ($agyPlugin.name -ne "reforge" -or $agyPlugin.version -ne $version) { throw "Antigravity plugin.json mismatch" }
    if ($agyHooks.'reforge-check'.Stop[0].command -ne "reforge hook stop --agent agy") {
        throw "Antigravity root hooks.json should invoke 'reforge hook stop --agent agy'"
    }
    if ($claudeHooks.hooks.Stop[0].hooks[0].command -ne "reforge hook stop --agent claude") {
        throw "Claude hooks/hooks.json should invoke 'reforge hook stop --agent claude'"
    }
    if ($dshHooks.hooks.Stop[0].hooks[0].command -ne "reforge hook stop --agent dsh") {
        throw "DSH hooks/dsh-hooks.json should invoke 'reforge hook stop --agent dsh'"
    }
    Assert-Contains (Join-Path $repoRoot "integrations\dsh\cordis.patch.yml") "dsh-hooks-claude-code"

    foreach ($removed in @(
        "hooks\json-top-field.awk",
        "hooks\json-escape.awk",
        "hooks\stop-common.sh",
        "hooks\reforge-agy-stop.sh",
        "hooks\reforge-claude-stop.sh",
        "hooks\reforge-stop.ps1"
    )) {
        Assert-Missing (Join-Path $repoRoot $removed)
    }

    # Verify -InstallCli wiring (-InstallCli:$false skips CLI; -SkipCli -InstallCli rejects conflict)
    $installCliFalseRoot = Join-Path $testRoot "install-cli-false"
    & $workflowInstaller -Agent gemini -ProjectDir $installCliFalseRoot -InstallCli:$false
    Assert-File (Join-Path $installCliFalseRoot "GEMINI.md")
    Assert-NoUtf8Bom (Join-Path $installCliFalseRoot "GEMINI.md")

    $conflictRejected = $false
    try {
        & $workflowInstaller -Agent gemini -ProjectDir $installCliFalseRoot -SkipCli -InstallCli
    } catch {
        $conflictRejected = $_.Exception.Message -match "Cannot specify both -SkipCli and -InstallCli"
    }
    if (-not $conflictRejected) { throw "Expected -SkipCli -InstallCli conflict error" }

    $comboRejected = $false
    try {
        & $workflowInstaller -Agent claude -PluginDir (Join-Path $testRoot "bad-combo") -Mode skills-only -SkipCli
    } catch {
        $comboRejected = $_.Exception.Message -match "Cannot combine -PluginDir with -Mode skills-only"
    }
    if (-not $comboRejected) { throw "Expected -PluginDir + -Mode skills-only conflict error" }

    $skills = Join-Path $testRoot "skills"
    & $workflowInstaller -Mode skills-only -SkillsDir $skills -SkipCli
    Assert-File (Join-Path $skills "reforge-analyze\SKILL.md")
    Assert-Missing (Join-Path $skills "reforge-plan")
    Assert-Contains (Join-Path $skills "reforge-analyze\SKILL.md") ('CLI `' + $escapedVersion + '`,')
    Assert-Contains (Join-Path $skills "reforge-analyze\SKILL.md") 'report schema `28`'
    Assert-NotContains (Join-Path $skills "reforge-analyze\SKILL.md") 'artifact schema 6|reforge-workflow'

    $plugin = Join-Path $testRoot "plugin"
    & $workflowInstaller -Mode plugin -PluginDir $plugin -SkipCli
    Assert-File (Join-Path $plugin ".codex-plugin\plugin.json")
    Assert-File (Join-Path $plugin $analyzeSkillRel)
    Assert-Missing (Join-Path $plugin ".codex\agents\reforge-investigator.toml")
    Assert-Contains (Join-Path $plugin ".codex-plugin\bundle.json") '"report_schema": 28'
    Assert-Contains (Join-Path $plugin ".codex-plugin\bundle.json") ('"cli_version": "' + $escapedVersion + '"')

    # CRITICAL: Managed-block upsert preserves existing user instructions in CLAUDE.md, GEMINI.md, AGENTS.md
    $preserveProj = Join-Path $testRoot "preserve-project"
    New-Item -ItemType Directory -Force -Path $preserveProj | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $preserveProj $claudeDocName), "# Team Claude Instructions`nNever deploy on Fridays.`n", $utf8NoBom)
    [System.IO.File]::WriteAllText((Join-Path $preserveProj "GEMINI.md"), "# Team Gemini Instructions`nKeep prompts concise.`n", $utf8NoBom)
    [System.IO.File]::WriteAllText((Join-Path $preserveProj $agentsDocName), "# Existing Repository Rules`nRun unit tests before commit.`n", $utf8NoBom)

    & $workflowInstaller -Agent claude -ProjectDir $preserveProj -SkipCli
    & $workflowInstaller -Agent gemini -ProjectDir $preserveProj -SkipCli
    & $workflowInstaller -Agent generic -ProjectDir $preserveProj -SkipCli

    $claudeDocPath = Join-Path $preserveProj $claudeDocName
    Assert-Contains $claudeDocPath "Team Claude Instructions"
    Assert-Contains $claudeDocPath "Never deploy on Fridays\."
    Assert-Contains $claudeDocPath "<!-- reforge:start -->"
    Assert-Contains $claudeDocPath "<!-- reforge:end -->"
    Assert-NoUtf8Bom $claudeDocPath

    Assert-Contains (Join-Path $preserveProj "GEMINI.md") "Team Gemini Instructions"
    Assert-Contains (Join-Path $preserveProj "GEMINI.md") "Keep prompts concise\."
    Assert-Contains (Join-Path $preserveProj "GEMINI.md") "<!-- reforge:start -->"

    Assert-Contains (Join-Path $preserveProj $agentsDocName) "Existing Repository Rules"
    Assert-Contains (Join-Path $preserveProj $agentsDocName) "Run unit tests before commit\."
    Assert-Contains (Join-Path $preserveProj $agentsDocName) "<!-- reforge:start -->"

    # Append trailing user notes after managed block and re-run with -Force: both before & after must survive verbatim
    $trailingNote = "`n" + "# Trailing Local Note`nKeep this footer.`n"
    [System.IO.File]::AppendAllText($claudeDocPath, $trailingNote, $utf8NoBom)
    & $workflowInstaller -Agent claude -ProjectDir $preserveProj -Force -SkipCli
    $claudeContent = Get-Content -LiteralPath $claudeDocPath -Raw
    Assert-Contains $claudeDocPath "Team Claude Instructions"
    Assert-Contains $claudeDocPath "Never deploy on Fridays\."
    Assert-Contains $claudeDocPath "Trailing Local Note"
    Assert-Contains $claudeDocPath "Keep this footer\."
    $startMatches = [regex]::Matches($claudeContent, "<!-- reforge:start -->").Count
    if ($startMatches -ne 1) { throw "Expected exactly 1 managed block after idempotent re-run, got $startMatches" }

    # Claude Code explicit -PluginDir and explicit -Mode plugin staging
    $claudePluginDir = Join-Path $testRoot "claude-plugin"
    & $workflowInstaller -Agent claude -PluginDir $claudePluginDir -SkipCli
    $null = Assert-ValidJson (Join-Path $claudePluginDir ".claude-plugin\plugin.json")
    $installedClaudeHooks = Assert-ValidJson (Join-Path $claudePluginDir "hooks\hooks.json")
    Assert-NoUtf8Bom (Join-Path $claudePluginDir "hooks\hooks.json")
    if ($installedClaudeHooks.hooks.Stop[0].hooks[0].command -ne "reforge hook stop --agent claude") {
        throw "Claude plugin hooks.json should invoke 'reforge hook stop --agent claude'"
    }
    Assert-File (Join-Path $claudePluginDir $analyzeSkillRel)

    $claudeModePluginRoot = Join-Path $testRoot "claude-mode-plugin"
    & $workflowInstaller -Agent claude -Mode plugin -RootDir $claudeModePluginRoot -SkipCli
    $null = Assert-ValidJson (Join-Path $claudeModePluginRoot "plugins\reforge\.claude-plugin\plugin.json")
    Assert-File (Join-Path $claudeModePluginRoot "plugins\reforge\hooks\hooks.json")
    Assert-Missing (Join-Path $claudeModePluginRoot $claudeDocName)

    # Antigravity (agy) global plugin, skills-only, and project-local
    $agyGlobal = Join-Path $testRoot "agy-global"
    & $workflowInstaller -Agent agy -RootDir $agyGlobal -SkipCli
    $null = Assert-ValidJson (Join-Path $agyGlobal "plugins\reforge\plugin.json")
    $installedAgyGlobalHooks = Assert-ValidJson (Join-Path $agyGlobal "plugins\reforge\hooks.json")
    Assert-NoUtf8Bom (Join-Path $agyGlobal "plugins\reforge\hooks.json")
    Assert-NoUtf8Bom (Join-Path $agyGlobal "plugins\reforge\rules\$agentsDocName")
    if ($installedAgyGlobalHooks.'reforge-check'.Stop[0].command -ne "reforge hook stop --agent agy") {
        throw "Antigravity global hooks.json should invoke 'reforge hook stop --agent agy'"
    }
    Assert-File (Join-Path $agyGlobal "plugins\reforge\$analyzeSkillRel")

    $agySkillsOnly = Join-Path $testRoot "agy-skills-only"
    & $workflowInstaller -Agent agy -Mode skills-only -RootDir $agySkillsOnly -SkipCli
    Assert-File (Join-Path $agySkillsOnly $analyzeSkillRel)
    Assert-Missing (Join-Path $agySkillsOnly "plugins")

    $agyProject = Join-Path $testRoot "agy-project"
    & $workflowInstaller -Agent agy -ProjectDir $agyProject -SkipCli
    $null = Assert-ValidJson (Join-Path $agyProject ".agents\plugins\reforge\plugin.json")
    $installedAgyProjectHooks = Assert-ValidJson (Join-Path $agyProject ".agents\plugins\reforge\hooks.json")
    if ($installedAgyProjectHooks.'reforge-check'.Stop[0].command -ne "reforge hook stop --agent agy") {
        throw "Antigravity project hooks.json should invoke 'reforge hook stop --agent agy'"
    }
    Assert-File (Join-Path $agyProject ".agents\plugins\reforge\$analyzeSkillRel")

    # DeepSeek Harness (dsh) global + project-local with resolved path substitution
    $dshGlobal = Join-Path $testRoot "dsh-global"
    New-Item -ItemType Directory -Force -Path $dshGlobal | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $dshGlobal "cordis.patch.yml"), "# existing user patch`n", $utf8NoBom)
    & $workflowInstaller -Agent dsh -RootDir $dshGlobal -SkipCli
    Assert-File (Join-Path $dshGlobal $agentsDocName)
    Assert-File (Join-Path $dshGlobal $analyzeSkillRel)
    $installedDshHooks = Assert-ValidJson (Join-Path $dshGlobal "hooks\dsh-hooks.json")
    if ($installedDshHooks.hooks.Stop[0].hooks[0].command -ne "reforge hook stop --agent dsh") {
        throw "DSH hooks/dsh-hooks.json should invoke 'reforge hook stop --agent dsh'"
    }
    Assert-File (Join-Path $dshGlobal "cordis.patch.reforge.yml")
    Assert-Contains (Join-Path $dshGlobal "cordis.patch.yml") "# existing user patch"
    Assert-Contains (Join-Path $dshGlobal "cordis.patch.reforge.yml") "dsh-global/hooks/dsh-hooks\.json"
    Assert-NotContains (Join-Path $dshGlobal "cordis.patch.reforge.yml") "/absolute/path/to/reforge-repo|__REFORGE_DSH_"

    $dshProject = Join-Path $testRoot "dsh-project"
    New-Item -ItemType Directory -Force -Path (Join-Path $dshProject ".dsh") | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $dshProject ".dsh\cordis.patch.yml"), "# existing project patch`n", $utf8NoBom)
    & $workflowInstaller -Agent dsh -ProjectDir $dshProject -SkipCli
    Assert-File (Join-Path $dshProject $agentsDocName)
    Assert-File (Join-Path $dshProject ".dsh\$analyzeSkillRel")
    Assert-File (Join-Path $dshProject ".dsh\hooks\dsh-hooks.json")
    Assert-File (Join-Path $dshProject ".dsh\cordis.patch.reforge.yml")
    Assert-Contains (Join-Path $dshProject ".dsh\cordis.patch.yml") "# existing project patch"
    Assert-Contains (Join-Path $dshProject ".dsh\cordis.patch.reforge.yml") "\.dsh/hooks/dsh-hooks\.json"

    # Cursor rule wording check
    $cursorProj = Join-Path $testRoot "cursor-project"
    & $workflowInstaller -Agent cursor -ProjectDir $cursorProj -SkipCli
    Assert-File (Join-Path $cursorProj ".cursor\rules\reforge.mdc")
    Assert-NotContains (Join-Path $cursorProj ".cursor\rules\reforge.mdc") "reforge-workflow|artifact v6|Do not edit source during planning"

    # Global -Agent all consistency (isolated child HOME & env homes; -RootDir must not leak)
    $allGlobalHome = Join-Path $testRoot "all-global-home"
    New-Item -ItemType Directory -Force -Path $allGlobalHome | Out-Null
    $allGlobalCodex = Join-Path $testRoot "all-global-codex"
    $allGlobalClaude = Join-Path $testRoot "all-global-claude"
    $allGlobalDsh = Join-Path $testRoot "all-global-dsh"
    $allGlobalXdg = Join-Path $testRoot "all-global-xdg"
    $psiAll = New-Object System.Diagnostics.ProcessStartInfo
    $psiAll.FileName = $psExe
    $psiAll.Arguments = "-NoProfile -InputFormat None -ExecutionPolicy Bypass -File `"$workflowInstaller`" -Agent all -RootDir `"$testRoot\should-not-leak`" -SkipCli"
    $psiAll.UseShellExecute = $false
    $psiAll.RedirectStandardOutput = $true
    $psiAll.RedirectStandardError = $true
    $psiAll.EnvironmentVariables["USERPROFILE"] = $allGlobalHome
    $psiAll.EnvironmentVariables["HOME"] = $allGlobalHome
    $psiAll.EnvironmentVariables["CODEX_HOME"] = $allGlobalCodex
    $psiAll.EnvironmentVariables["CLAUDE_HOME"] = $allGlobalClaude
    $psiAll.EnvironmentVariables.Remove("AGY_CONFIG_HOME")
    $psiAll.EnvironmentVariables["DSH_HOME"] = $allGlobalDsh
    $psiAll.EnvironmentVariables["XDG_CONFIG_HOME"] = $allGlobalXdg
    $procAll = [System.Diagnostics.Process]::Start($psiAll)
    $allOutTask = $procAll.StandardOutput.ReadToEndAsync()
    $allErrTask = $procAll.StandardError.ReadToEndAsync()
    $procAll.WaitForExit()
    if ($procAll.ExitCode -ne 0) {
        throw "Global -Agent all failed (exit $($procAll.ExitCode)): $($allOutTask.Result) $($allErrTask.Result)"
    }
    Assert-Missing (Join-Path $testRoot "should-not-leak")
    Assert-File (Join-Path $allGlobalCodex "plugins\reforge\.codex-plugin\plugin.json")
    Assert-File (Join-Path $allGlobalHome ".gemini\config\plugins\reforge\plugin.json")
    Assert-File (Join-Path $allGlobalHome ".gemini\config\plugins\reforge\hooks.json")
    Assert-File (Join-Path $allGlobalClaude $claudeDocName)
    Assert-File (Join-Path $allGlobalClaude $analyzeSkillRel)
    Assert-File (Join-Path $allGlobalDsh $agentsDocName)
    Assert-File (Join-Path $allGlobalDsh "cordis.patch.reforge.yml")
    Assert-File (Join-Path $allGlobalHome ".gemini\GEMINI.md")
    Assert-File (Join-Path $allGlobalHome ".codebuddy\CODEBUDDY.md")
    Assert-File (Join-Path $allGlobalHome ".cursor\rules\reforge.mdc")
    Assert-File (Join-Path $allGlobalHome ".agents\$agentsDocName")

    Write-Host "PowerShell installer tests passed"
} finally {
    $resolvedTestRoot = [IO.Path]::GetFullPath($testRoot)
    $resolvedTempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    if ($resolvedTestRoot.StartsWith($resolvedTempRoot, [StringComparison]::OrdinalIgnoreCase) -and (Test-Path -LiteralPath $resolvedTestRoot)) {
        Remove-Item -LiteralPath $resolvedTestRoot -Recurse -Force
    }
}
