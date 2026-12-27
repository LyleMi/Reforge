$ErrorActionPreference = "Stop"
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = (Resolve-Path (Join-Path $scriptDir "..")).Path
$workflowInstaller = Join-Path $scriptDir "install-agent-workflow.ps1"
$canonicalInstaller = Join-Path $scriptDir "install-reforge.ps1"
$stopHookPs1 = Join-Path $repoRoot "hooks\reforge-stop.ps1"
$testRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("reforge-agent-workflow-test-" + [System.IO.Path]::GetRandomFileName())
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
$analyzeSkillRel = "skills\reforge-analyze\SKILL.md"
$agentsDocName = "AGENTS.md"
$psExe = (Get-Process -Id $PID).Path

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

function Invoke-StopHookPs1 {
    param(
        [string]$Payload,
        [string[]]$ExtraArgs = @(),
        [string]$PathPrefix = ""
    )
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $psExe
    $argParts = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", ('"' + $stopHookPs1 + '"')) + $ExtraArgs
    $psi.Arguments = ($argParts -join " ")
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8NoBom
    $psi.StandardErrorEncoding = $utf8NoBom
    if ($PathPrefix) {
        $psi.EnvironmentVariables["PATH"] = $PathPrefix + [IO.Path]::PathSeparator + $env:PATH
    }
    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    [void]$proc.Start()
    $stdinWriter = New-Object System.IO.StreamWriter($proc.StandardInput.BaseStream, $utf8NoBom)
    if ($null -ne $Payload -and $Payload.Length -gt 0) {
        $stdinWriter.Write($Payload)
    }
    $stdinWriter.Flush()
    $stdinWriter.Close()
    $outTask = $proc.StandardOutput.ReadToEndAsync()
    $errTask = $proc.StandardError.ReadToEndAsync()
    if (-not $proc.WaitForExit(60000)) {
        try { $proc.Kill() } catch {}
        throw "hooks/reforge-stop.ps1 timed out after 60s for payload: $Payload"
    }
    $stdout = $outTask.Result
    $stderr = $errTask.Result
    return @{
        ExitCode = $proc.ExitCode
        Stdout   = $stdout.Trim()
        Stderr   = $stderr.Trim()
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
    & $canonicalInstaller -Help | Out-Null

    # Validate repo manifests and hook definitions
    $codexPlugin = Assert-ValidJson (Join-Path $repoRoot ".codex-plugin\plugin.json")
    $codexBundle = Assert-ValidJson (Join-Path $repoRoot ".codex-plugin\bundle.json")
    $claudePlugin = Assert-ValidJson (Join-Path $repoRoot ".claude-plugin\plugin.json")
    $claudeMarketplace = Assert-ValidJson (Join-Path $repoRoot ".claude-plugin\marketplace.json")
    $agyPlugin = Assert-ValidJson (Join-Path $repoRoot ".antigravity-plugin\plugin.json")
    $agyHooks = Assert-ValidJson (Join-Path $repoRoot "hooks.json")
    $claudeHooks = Assert-ValidJson (Join-Path $repoRoot "hooks\hooks.json")

    if ($codexPlugin.version -ne $version) { throw "Codex plugin.json version mismatch (expected $version)" }
    if ($codexBundle.cli_version -ne $version -or $codexBundle.report_schema -ne 27) { throw "Codex bundle.json mismatch" }
    if ($claudePlugin.name -ne "reforge" -or $claudePlugin.version -ne $version) { throw "Claude plugin.json mismatch" }
    if ($claudeMarketplace.metadata.version -ne $version -or $claudeMarketplace.plugins[0].version -ne $version -or $claudeMarketplace.plugins[0].source -ne "./") {
        throw "Claude marketplace.json mismatch"
    }
    if ($agyPlugin.name -ne "reforge" -or $agyPlugin.version -ne $version) { throw "Antigravity plugin.json mismatch" }
    if (-not $agyHooks.'reforge-check'.Stop -or $agyHooks.'reforge-check'.Stop.Count -lt 1) { throw "Antigravity hooks.json missing reforge-check.Stop" }
    if ($agyHooks.'reforge-check'.Stop[0].command -notmatch 'PLUGIN_ROOT') { throw "Antigravity root hooks.json should reference PLUGIN_ROOT" }
    if (-not $claudeHooks.hooks.Stop -or $claudeHooks.hooks.Stop.Count -lt 1) { throw "Claude hooks/hooks.json missing hooks.Stop" }
    Assert-Contains (Join-Path $repoRoot "integrations\dsh\cordis.patch.yml") "dsh-hooks-claude-code"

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
    $agents = Join-Path $testRoot "agents"
    & $workflowInstaller -Mode skills-only -SkillsDir $skills -AgentDir $agents -SkipCli
    Assert-File (Join-Path $skills "reforge-analyze\SKILL.md")
    Assert-Missing (Join-Path $skills "reforge-plan")
    Assert-File (Join-Path $agents "reforge-investigator.toml")
    Assert-Contains (Join-Path $skills "reforge-analyze\SKILL.md") ('CLI `' + $escapedVersion + '`,')
    Assert-Contains (Join-Path $skills "reforge-analyze\SKILL.md") 'report schema `27`'
    Assert-Contains (Join-Path $agents "reforge-investigator.toml") ('Require CLI ' + $escapedVersion + ' and')
    Assert-Contains (Join-Path $agents "reforge-investigator.toml") 'artifact schema 6'

    $guardSkills = Join-Path $testRoot "guard-skills"
    $guardAgents = Join-Path $testRoot "guard-agents"
    & $workflowInstaller -Mode skills-only -SkillsDir $guardSkills -AgentDir $guardAgents -SkipCli -WithGuard
    foreach ($skill in @("reforge-analyze", "reforge-plan", "reforge-apply", "reforge-verify")) {
        Assert-File (Join-Path $guardSkills "$skill\SKILL.md")
        Assert-Contains (Join-Path $guardSkills "$skill\SKILL.md") ('CLI `' + $escapedVersion + '`,')
    }

    $plugin = Join-Path $testRoot "plugin"
    & $workflowInstaller -Mode plugin -PluginDir $plugin -SkipAgent -SkipCli
    Assert-File (Join-Path $plugin ".codex-plugin\plugin.json")
    Assert-File (Join-Path $plugin $analyzeSkillRel)
    Assert-Missing (Join-Path $plugin ".codex\agents\reforge-investigator.toml")
    Assert-Contains (Join-Path $plugin ".codex-plugin\bundle.json") '"report_schema": 27'
    Assert-Contains (Join-Path $plugin ".codex-plugin\bundle.json") ('"cli_version": "' + $escapedVersion + '"')
    Assert-Contains (Join-Path $plugin $analyzeSkillRel) 'report schema `27`'

    # Claude Code explicit -PluginDir and explicit -Mode plugin staging
    $claudePluginDir = Join-Path $testRoot "claude-plugin"
    & $workflowInstaller -Agent claude -PluginDir $claudePluginDir -SkipCli
    $null = Assert-ValidJson (Join-Path $claudePluginDir ".claude-plugin\plugin.json")
    $installedClaudeHooks = Assert-ValidJson (Join-Path $claudePluginDir "hooks\hooks.json")
    Assert-NoUtf8Bom (Join-Path $claudePluginDir "hooks\hooks.json")
    if ($installedClaudeHooks.hooks.Stop[0].hooks[0].command -notmatch 'reforge-stop\.ps1') {
        throw "Windows Claude plugin hooks.json should invoke reforge-stop.ps1"
    }
    Assert-File (Join-Path $claudePluginDir "hooks\stop-common.sh")
    Assert-File (Join-Path $claudePluginDir "hooks\json-top-field.awk")
    Assert-File (Join-Path $claudePluginDir "hooks\reforge-claude-stop.sh")
    Assert-File (Join-Path $claudePluginDir "hooks\reforge-stop.ps1")
    Assert-File (Join-Path $claudePluginDir $analyzeSkillRel)

    $claudeModePluginRoot = Join-Path $testRoot "claude-mode-plugin"
    & $workflowInstaller -Agent claude -Mode plugin -RootDir $claudeModePluginRoot -SkipCli
    $null = Assert-ValidJson (Join-Path $claudeModePluginRoot "plugins\reforge\.claude-plugin\plugin.json")
    Assert-File (Join-Path $claudeModePluginRoot "plugins\reforge\hooks\reforge-stop.ps1")
    Assert-Missing (Join-Path $claudeModePluginRoot "CLAUDE.md")

    # Antigravity (agy) global plugin, guard, skills-only, and project-local
    $agyGlobal = Join-Path $testRoot "agy-global"
    & $workflowInstaller -Agent agy -RootDir $agyGlobal -SkipCli
    $null = Assert-ValidJson (Join-Path $agyGlobal "plugins\reforge\plugin.json")
    $installedAgyGlobalHooks = Assert-ValidJson (Join-Path $agyGlobal "plugins\reforge\hooks.json")
    Assert-NoUtf8Bom (Join-Path $agyGlobal "plugins\reforge\hooks.json")
    Assert-NoUtf8Bom (Join-Path $agyGlobal "plugins\reforge\rules\$agentsDocName")
    if ($installedAgyGlobalHooks.'reforge-check'.Stop[0].command -notmatch 'reforge-stop\.ps1') {
        throw "Windows Antigravity global hooks.json should invoke reforge-stop.ps1"
    }
    if ($installedAgyGlobalHooks.'reforge-check'.Stop[0].command -match '\./hooks/') {
        throw "Windows Antigravity global hooks.json must not use fragile CWD-relative ./hooks/"
    }
    Assert-File (Join-Path $agyGlobal "plugins\reforge\hooks\stop-common.sh")
    Assert-File (Join-Path $agyGlobal "plugins\reforge\hooks\reforge-agy-stop.sh")
    Assert-File (Join-Path $agyGlobal "plugins\reforge\hooks\reforge-stop.ps1")
    Assert-File (Join-Path $agyGlobal "plugins\reforge\rules\$agentsDocName")
    Assert-File (Join-Path $agyGlobal "plugins\reforge\$analyzeSkillRel")
    Assert-Missing (Join-Path $agyGlobal "plugins\reforge\skills\reforge-plan")

    $agyGlobalGuard = Join-Path $testRoot "agy-global-guard"
    & $workflowInstaller -Agent agy -RootDir $agyGlobalGuard -WithGuard -SkipCli
    foreach ($skill in @("reforge-analyze", "reforge-plan", "reforge-apply", "reforge-verify")) {
        Assert-File (Join-Path $agyGlobalGuard "plugins\reforge\skills\$skill\SKILL.md")
    }

    $agySkillsOnly = Join-Path $testRoot "agy-skills-only"
    & $workflowInstaller -Agent agy -Mode skills-only -RootDir $agySkillsOnly -SkipCli
    Assert-File (Join-Path $agySkillsOnly $analyzeSkillRel)
    Assert-Missing (Join-Path $agySkillsOnly "plugins")

    $agyProject = Join-Path $testRoot "agy-project"
    & $workflowInstaller -Agent agy -ProjectDir $agyProject -SkipCli
    $null = Assert-ValidJson (Join-Path $agyProject ".agents\plugins\reforge\plugin.json")
    $installedAgyProjectHooks = Assert-ValidJson (Join-Path $agyProject ".agents\plugins\reforge\hooks.json")
    Assert-NoUtf8Bom (Join-Path $agyProject ".agents\plugins\reforge\hooks.json")
    if ($installedAgyProjectHooks.'reforge-check'.Stop[0].command -notmatch 'PLUGIN_ROOT' -or $installedAgyProjectHooks.'reforge-check'.Stop[0].command -notmatch 'reforge-stop\.ps1') {
        throw "Windows Antigravity project hooks.json should reference PLUGIN_ROOT and reforge-stop.ps1"
    }
    Assert-File (Join-Path $agyProject ".agents\plugins\reforge\hooks\stop-common.sh")
    Assert-File (Join-Path $agyProject ".agents\plugins\reforge\hooks\reforge-agy-stop.sh")
    Assert-File (Join-Path $agyProject ".agents\plugins\reforge\hooks\reforge-stop.ps1")
    Assert-File (Join-Path $agyProject ".agents\plugins\reforge\rules\$agentsDocName")
    Assert-File (Join-Path $agyProject ".agents\plugins\reforge\$analyzeSkillRel")

    $agyProjectSkills = Join-Path $testRoot "agy-project-skills"
    & $workflowInstaller -Agent agy -Mode skills-only -ProjectDir $agyProjectSkills -SkipCli
    Assert-File (Join-Path $agyProjectSkills $agentsDocName)
    Assert-NoUtf8Bom (Join-Path $agyProjectSkills $agentsDocName)
    Assert-File (Join-Path $agyProjectSkills ".agents\$analyzeSkillRel")
    Assert-Missing (Join-Path $agyProjectSkills ".agents\plugins")

    # DeepSeek Harness (dsh) global + project-local without clobbering cordis.patch.yml
    $dshGlobal = Join-Path $testRoot "dsh-global"
    New-Item -ItemType Directory -Force -Path $dshGlobal | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $dshGlobal "cordis.patch.yml"), "# existing user patch`n", $utf8NoBom)
    & $workflowInstaller -Agent dsh -RootDir $dshGlobal -SkipCli
    Assert-File (Join-Path $dshGlobal $agentsDocName)
    Assert-NoUtf8Bom (Join-Path $dshGlobal $agentsDocName)
    Assert-File (Join-Path $dshGlobal $analyzeSkillRel)
    Assert-File (Join-Path $dshGlobal "cordis.patch.reforge.yml")
    Assert-Contains (Join-Path $dshGlobal "cordis.patch.yml") "# existing user patch"

    $dshProject = Join-Path $testRoot "dsh-project"
    New-Item -ItemType Directory -Force -Path (Join-Path $dshProject ".dsh") | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $dshProject ".dsh\cordis.patch.yml"), "# existing project patch`n", $utf8NoBom)
    & $workflowInstaller -Agent dsh -ProjectDir $dshProject -SkipCli
    Assert-File (Join-Path $dshProject $agentsDocName)
    Assert-File (Join-Path $dshProject ".dsh\$analyzeSkillRel")
    Assert-File (Join-Path $dshProject ".dsh\cordis.patch.reforge.yml")
    Assert-Contains (Join-Path $dshProject ".dsh\cordis.patch.yml") "# existing project patch"

    $projectRoot = Join-Path $testRoot "all-project"
    & $workflowInstaller -Agent all -ProjectDir $projectRoot -SkipCli
    Assert-File (Join-Path $projectRoot "CLAUDE.md")
    Assert-NoUtf8Bom (Join-Path $projectRoot "CLAUDE.md")
    Assert-File (Join-Path $projectRoot "GEMINI.md")
    Assert-File (Join-Path $projectRoot $agentsDocName)
    Assert-File (Join-Path $projectRoot "CODEBUDDY.md")
    Assert-File (Join-Path $projectRoot ".cursor\rules\reforge.mdc")
    Assert-NoUtf8Bom (Join-Path $projectRoot ".cursor\rules\reforge.mdc")
    Assert-File (Join-Path $projectRoot ".claude\$analyzeSkillRel")
    Assert-File (Join-Path $projectRoot ".dsh\$analyzeSkillRel")
    Assert-File (Join-Path $projectRoot ".dsh\cordis.patch.reforge.yml")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\plugin.json")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\hooks.json")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\hooks\reforge-agy-stop.sh")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\hooks\reforge-stop.ps1")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\rules\$agentsDocName")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\$analyzeSkillRel")
    Assert-File (Join-Path $projectRoot ".opencode\$analyzeSkillRel")
    Assert-File (Join-Path $projectRoot ".codebuddy\$analyzeSkillRel")
    Assert-File (Join-Path $projectRoot ".agents\$analyzeSkillRel")
    & $workflowInstaller -Agent all -ProjectDir $projectRoot -Force -SkipCli

    # Global -Agent all consistency (isolated child HOME & env homes; -RootDir must not leak)
    $allGlobalHome = Join-Path $testRoot "all-global-home"
    New-Item -ItemType Directory -Force -Path $allGlobalHome | Out-Null
    $allGlobalCodex = Join-Path $testRoot "all-global-codex"
    $allGlobalClaude = Join-Path $testRoot "all-global-claude"
    $allGlobalAgy = Join-Path $testRoot "all-global-agy"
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
    $psiAll.EnvironmentVariables["AGY_CONFIG_HOME"] = $allGlobalAgy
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
    Assert-File (Join-Path $allGlobalCodex "plugins\reforge\.codex\agents\reforge-investigator.toml")
    Assert-File (Join-Path $allGlobalAgy "plugins\reforge\plugin.json")
    Assert-File (Join-Path $allGlobalAgy "plugins\reforge\hooks\reforge-stop.ps1")
    Assert-File (Join-Path $allGlobalClaude "CLAUDE.md")
    Assert-File (Join-Path $allGlobalClaude $analyzeSkillRel)
    Assert-File (Join-Path $allGlobalDsh $agentsDocName)
    Assert-File (Join-Path $allGlobalDsh "cordis.patch.reforge.yml")
    Assert-File (Join-Path $allGlobalHome ".gemini\GEMINI.md")
    Assert-File (Join-Path $allGlobalHome ".codebuddy\CODEBUDDY.md")
    Assert-File (Join-Path $allGlobalHome ".cursor\rules\reforge.mdc")
    Assert-File (Join-Path $allGlobalHome ".agents\$agentsDocName")

    $globalCases = @(
        [pscustomobject]@{ Agent = "claude"; Instruction = "CLAUDE.md"; Skills = $analyzeSkillRel },
        [pscustomobject]@{ Agent = "dsh"; Instruction = $agentsDocName; Skills = $analyzeSkillRel },
        [pscustomobject]@{ Agent = "gemini"; Instruction = "GEMINI.md"; Skills = $null },
        [pscustomobject]@{ Agent = "opencode"; Instruction = $agentsDocName; Skills = $analyzeSkillRel },
        [pscustomobject]@{ Agent = "codebuddy"; Instruction = "CODEBUDDY.md"; Skills = $analyzeSkillRel },
        [pscustomobject]@{ Agent = "cursor"; Instruction = "rules\reforge.mdc"; Skills = $null },
        [pscustomobject]@{ Agent = "generic"; Instruction = $agentsDocName; Skills = $analyzeSkillRel }
    )
    foreach ($case in $globalCases) {
        $root = Join-Path $testRoot "$($case.Agent)-global-case"
        & $workflowInstaller -Agent $case.Agent -RootDir $root -SkipCli
        Assert-File (Join-Path $root $case.Instruction)
        Assert-NoUtf8Bom (Join-Path $root $case.Instruction)
        if ($case.Skills) {
            Assert-File (Join-Path $root $case.Skills)
        } else {
            Assert-Missing (Join-Path $root "skills")
        }
    }

    # Test native PowerShell Stop hook hooks/reforge-stop.ps1 (loop guards, auto-detection, finding vs error)
    $r1 = Invoke-StopHookPs1 -Payload '{"continuationActive":true,"terminationReason":"NO_TOOL_CALL","cwd":"C:\\nonexistent"}'
    if ($r1.ExitCode -ne 0 -or $r1.Stdout -ne "{}") { throw "reforge-stop.ps1 agy loop guard failed: $($r1 | ConvertTo-Json -Compress)" }

    $r2 = Invoke-StopHookPs1 -Payload '{"continuationActive":false,"terminationReason":"USER_CANCELED","cwd":"C:\\nonexistent"}'
    if ($r2.ExitCode -ne 0 -or $r2.Stdout -ne "{}") { throw "reforge-stop.ps1 agy terminationReason guard failed" }

    $r3 = Invoke-StopHookPs1 -Payload '{"stop_hook_active":true,"cwd":"C:\\nonexistent"}'
    if ($r3.ExitCode -ne 0 -or $r3.Stdout -ne "") { throw "reforge-stop.ps1 claude loop guard failed" }

    $hookRepo = Join-Path $testRoot "hook-repo"
    $hookBin = Join-Path $testRoot "hook-bin"
    New-Item -ItemType Directory -Force -Path $hookRepo, $hookBin | Out-Null
    & git -C $hookRepo init -q | Out-Null
    & git -C $hookRepo config user.email "ci@example.com" | Out-Null
    & git -C $hookRepo config user.name "Reforge CI" | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $hookRepo "a.txt"), "clean`n", $utf8NoBom)
    & git -C $hookRepo add a.txt | Out-Null
    & git -C $hookRepo commit -q -m "init" | Out-Null

    $realGit = (Get-Command git).Source
    $gitCountFile = Join-Path $testRoot "git-count.txt"
    $gitWrapper = "@echo off`r`necho x>>`"$gitCountFile`"`r`n`"$realGit`" %*`r`nexit /b %ERRORLEVEL%`r`n"
    [System.IO.File]::WriteAllText((Join-Path $hookBin "git.cmd"), $gitWrapper, $utf8NoBom)

    # Clean worktree -> fail-open even with failing reforge stub (pure .cmd stub avoids nested PowerShell startup)
    $stubOutFile = Join-Path $hookBin "reforge-out.txt"
    $stubCmdPath = Join-Path $hookBin "reforge.cmd"
    $esc = [string][char]0x1b
    [System.IO.File]::WriteAllText($stubOutFile, "reforge check: FAIL (1 finding(s) across 1 changed file(s); 0 preexisting skipped)`r`n${esc}[31m1. [reforge.codebase.large_file] Large file${esc}[0m`r`n", $utf8NoBom)
    [System.IO.File]::WriteAllText($stubCmdPath, "@echo off`r`ntype `"$stubOutFile`"`r`nexit /b 1`r`n", $utf8NoBom)

    $agyPayload = ([ordered]@{ continuationActive = $false; terminationReason = "NO_TOOL_CALL"; cwd = $hookRepo } | ConvertTo-Json -Compress)
    $claudePayload = ([ordered]@{ stop_hook_active = $false; cwd = $hookRepo } | ConvertTo-Json -Compress)

    $rClean = Invoke-StopHookPs1 -Payload $agyPayload -PathPrefix $hookBin
    if ($rClean.ExitCode -ne 0 -or $rClean.Stdout -ne "{}") { throw "Clean repo should emit {} for agy, got: $($rClean.Stdout)" }

    # Dirty worktree + finding failure -> agy emits continue, claude emits block, git status called once
    [System.IO.File]::WriteAllText((Join-Path $hookRepo "a.txt"), "dirty`n", $utf8NoBom)

    if (Test-Path -LiteralPath $gitCountFile) { Remove-Item -LiteralPath $gitCountFile -Force }
    $rAgyFail = Invoke-StopHookPs1 -Payload $agyPayload -PathPrefix $hookBin
    if ($rAgyFail.ExitCode -ne 0) { throw "agy finding failure hook should exit 0" }
    $agyObj = $rAgyFail.Stdout | ConvertFrom-Json
    if ($agyObj.decision -ne "continue" -or $agyObj.reason -notmatch 'reforge\.codebase\.large_file') {
        throw "Unexpected agy finding JSON: $($rAgyFail.Stdout)"
    }
    if ((Get-Content -LiteralPath $gitCountFile).Count -ne 1) {
        throw "Expected exactly 1 git status call in reforge-stop.ps1, got $((Get-Content -LiteralPath $gitCountFile).Count)"
    }

    if (Test-Path -LiteralPath $gitCountFile) { Remove-Item -LiteralPath $gitCountFile -Force }
    $rClaudeFail = Invoke-StopHookPs1 -Payload $claudePayload -PathPrefix $hookBin
    if ($rClaudeFail.ExitCode -ne 0) { throw "claude finding failure hook should exit 0" }
    $claudeObj = $rClaudeFail.Stdout | ConvertFrom-Json
    if ($claudeObj.decision -ne "block" -or $claudeObj.reason -notmatch 'reforge\.codebase\.large_file') {
        throw "Unexpected claude finding JSON: $($rClaudeFail.Stdout)"
    }
    if ((Get-Content -LiteralPath $gitCountFile).Count -ne 1) {
        throw "Expected exactly 1 git status call in reforge-stop.ps1 (claude), got $((Get-Content -LiteralPath $gitCountFile).Count)"
    }

    # Config/IO error (exit 1 without "reforge check: FAIL") -> must fail open
    [System.IO.File]::WriteAllText($stubCmdPath, "@echo off`r`necho Error: failed to parse reforge.toml 1>&2`r`nexit /b 1`r`n", $utf8NoBom)
    $rAgyCfgErr = Invoke-StopHookPs1 -Payload $agyPayload -PathPrefix $hookBin
    if ($rAgyCfgErr.ExitCode -ne 0 -or $rAgyCfgErr.Stdout -ne "{}") { throw "Config error should fail open for agy, got: $($rAgyCfgErr.Stdout)" }
    $rClaudeCfgErr = Invoke-StopHookPs1 -Payload $claudePayload -PathPrefix $hookBin
    if ($rClaudeCfgErr.ExitCode -ne 0 -or $rClaudeCfgErr.Stdout -ne "") { throw "Config error should fail open for claude, got: $($rClaudeCfgErr.Stdout)" }

    # CLI usage error (exit 2) -> must fail open
    [System.IO.File]::WriteAllText($stubCmdPath, "@echo off`r`necho error: unexpected argument 1>&2`r`nexit /b 2`r`n", $utf8NoBom)
    $rAgyUsage = Invoke-StopHookPs1 -Payload $agyPayload -PathPrefix $hookBin
    if ($rAgyUsage.ExitCode -ne 0 -or $rAgyUsage.Stdout -ne "{}") { throw "Usage error (exit 2) should fail open for agy, got: $($rAgyUsage.Stdout)" }
    $rClaudeUsage = Invoke-StopHookPs1 -Payload $claudePayload -PathPrefix $hookBin
    if ($rClaudeUsage.ExitCode -ne 0 -or $rClaudeUsage.Stdout -ne "") { throw "Usage error (exit 2) should fail open for claude, got: $($rClaudeUsage.Stdout)" }

    Write-Host "PowerShell installer tests passed"
} finally {
    $resolvedTestRoot = [IO.Path]::GetFullPath($testRoot)
    $resolvedTempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    if ($resolvedTestRoot.StartsWith($resolvedTempRoot, [StringComparison]::OrdinalIgnoreCase) -and (Test-Path -LiteralPath $resolvedTestRoot)) {
        Remove-Item -LiteralPath $resolvedTestRoot -Recurse -Force
    }
}
