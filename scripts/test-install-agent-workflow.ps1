$ErrorActionPreference = "Stop"
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = (Resolve-Path (Join-Path $scriptDir "..")).Path
$workflowInstaller = Join-Path $scriptDir "install-agent-workflow.ps1"
$canonicalInstaller = Join-Path $scriptDir "install-reforge.ps1"
$testRoot = Join-Path ([IO.Path]::GetTempPath()) "reforge-agent-workflow-test-$PID"
$analyzeSkillRel = "skills\reforge-analyze\SKILL.md"
$agentsDocName = "AGENTS.md"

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

    if ($codexPlugin.version -ne "0.4.0") { throw "Codex plugin.json version mismatch" }
    if ($codexBundle.cli_version -ne "0.4.0" -or $codexBundle.report_schema -ne 27) { throw "Codex bundle.json mismatch" }
    if ($claudePlugin.name -ne "reforge" -or $claudePlugin.version -ne "0.4.0") { throw "Claude plugin.json mismatch" }
    if ($claudeMarketplace.metadata.version -ne "0.4.0" -or $claudeMarketplace.plugins[0].version -ne "0.4.0" -or $claudeMarketplace.plugins[0].source -ne "./") {
        throw "Claude marketplace.json mismatch"
    }
    if ($agyPlugin.name -ne "reforge" -or $agyPlugin.version -ne "0.4.0") { throw "Antigravity plugin.json mismatch" }
    if (-not $agyHooks.'reforge-check'.Stop -or $agyHooks.'reforge-check'.Stop.Count -lt 1) { throw "Antigravity hooks.json missing reforge-check.Stop" }
    if (-not $claudeHooks.hooks.Stop -or $claudeHooks.hooks.Stop.Count -lt 1) { throw "Claude hooks/hooks.json missing hooks.Stop" }
    Assert-Contains (Join-Path $repoRoot "integrations\dsh\cordis.patch.yml") "dsh-hooks-claude-code"

    $skills = Join-Path $testRoot "skills"
    $agents = Join-Path $testRoot "agents"
    & $workflowInstaller -Mode skills-only -SkillsDir $skills -AgentDir $agents -SkipCli
    Assert-File (Join-Path $skills "reforge-analyze\SKILL.md")
    Assert-Missing (Join-Path $skills "reforge-plan")
    Assert-File (Join-Path $agents "reforge-investigator.toml")
    Assert-Contains (Join-Path $skills "reforge-analyze\SKILL.md") 'CLI `0\.4\.0`,'
    Assert-Contains (Join-Path $skills "reforge-analyze\SKILL.md") 'report schema `27`'
    Assert-Contains (Join-Path $agents "reforge-investigator.toml") 'Require CLI 0\.4\.0 and'
    Assert-Contains (Join-Path $agents "reforge-investigator.toml") 'artifact schema 6'

    $guardSkills = Join-Path $testRoot "guard-skills"
    $guardAgents = Join-Path $testRoot "guard-agents"
    & $workflowInstaller -Mode skills-only -SkillsDir $guardSkills -AgentDir $guardAgents -SkipCli -WithGuard
    foreach ($skill in @("reforge-analyze", "reforge-plan", "reforge-apply", "reforge-verify")) {
        Assert-File (Join-Path $guardSkills "$skill\SKILL.md")
        Assert-Contains (Join-Path $guardSkills "$skill\SKILL.md") 'CLI `0\.4\.0`,'
    }

    $plugin = Join-Path $testRoot "plugin"
    & $workflowInstaller -Mode plugin -PluginDir $plugin -SkipAgent -SkipCli
    Assert-File (Join-Path $plugin ".codex-plugin\plugin.json")
    Assert-File (Join-Path $plugin $analyzeSkillRel)
    Assert-Missing (Join-Path $plugin ".codex\agents\reforge-investigator.toml")
    Assert-Contains (Join-Path $plugin ".codex-plugin\bundle.json") '"report_schema": 27'
    Assert-Contains (Join-Path $plugin ".codex-plugin\bundle.json") '"cli_version": "0\.4\.0"'
    Assert-Contains (Join-Path $plugin $analyzeSkillRel) 'report schema `27`'

    # Claude Code optional plugin staging
    $claudePluginDir = Join-Path $testRoot "claude-plugin"
    & $workflowInstaller -Agent claude -PluginDir $claudePluginDir -SkipCli
    $null = Assert-ValidJson (Join-Path $claudePluginDir ".claude-plugin\plugin.json")
    $null = Assert-ValidJson (Join-Path $claudePluginDir "hooks\hooks.json")
    Assert-File (Join-Path $claudePluginDir "hooks\stop-common.sh")
    Assert-File (Join-Path $claudePluginDir "hooks\json-top-field.awk")
    Assert-File (Join-Path $claudePluginDir "hooks\reforge-claude-stop.sh")
    Assert-File (Join-Path $claudePluginDir $analyzeSkillRel)

    # Antigravity (agy) global plugin, guard, skills-only, and project-local
    $agyGlobal = Join-Path $testRoot "agy-global"
    & $workflowInstaller -Agent agy -RootDir $agyGlobal -SkipCli
    $null = Assert-ValidJson (Join-Path $agyGlobal "plugins\reforge\plugin.json")
    $null = Assert-ValidJson (Join-Path $agyGlobal "plugins\reforge\hooks.json")
    Assert-File (Join-Path $agyGlobal "plugins\reforge\hooks\stop-common.sh")
    Assert-File (Join-Path $agyGlobal "plugins\reforge\hooks\reforge-agy-stop.sh")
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
    $null = Assert-ValidJson (Join-Path $agyProject ".agents\plugins\reforge\hooks.json")
    Assert-File (Join-Path $agyProject ".agents\plugins\reforge\hooks\stop-common.sh")
    Assert-File (Join-Path $agyProject ".agents\plugins\reforge\hooks\reforge-agy-stop.sh")
    Assert-File (Join-Path $agyProject ".agents\plugins\reforge\rules\$agentsDocName")
    Assert-File (Join-Path $agyProject ".agents\plugins\reforge\$analyzeSkillRel")

    $agyProjectSkills = Join-Path $testRoot "agy-project-skills"
    & $workflowInstaller -Agent agy -Mode skills-only -ProjectDir $agyProjectSkills -SkipCli
    Assert-File (Join-Path $agyProjectSkills $agentsDocName)
    Assert-File (Join-Path $agyProjectSkills ".agents\$analyzeSkillRel")
    Assert-Missing (Join-Path $agyProjectSkills ".agents\plugins")

    # DeepSeek Harness (dsh) global + project-local without clobbering cordis.patch.yml
    $dshGlobal = Join-Path $testRoot "dsh-global"
    New-Item -ItemType Directory -Force -Path $dshGlobal | Out-Null
    Set-Content -Path (Join-Path $dshGlobal "cordis.patch.yml") -Value "# existing user patch"
    & $workflowInstaller -Agent dsh -RootDir $dshGlobal -SkipCli
    Assert-File (Join-Path $dshGlobal $agentsDocName)
    Assert-File (Join-Path $dshGlobal $analyzeSkillRel)
    Assert-File (Join-Path $dshGlobal "cordis.patch.reforge.yml")
    Assert-Contains (Join-Path $dshGlobal "cordis.patch.yml") "# existing user patch"

    $dshProject = Join-Path $testRoot "dsh-project"
    New-Item -ItemType Directory -Force -Path (Join-Path $dshProject ".dsh") | Out-Null
    Set-Content -Path (Join-Path $dshProject ".dsh\cordis.patch.yml") -Value "# existing project patch"
    & $workflowInstaller -Agent dsh -ProjectDir $dshProject -SkipCli
    Assert-File (Join-Path $dshProject $agentsDocName)
    Assert-File (Join-Path $dshProject ".dsh\$analyzeSkillRel")
    Assert-File (Join-Path $dshProject ".dsh\cordis.patch.reforge.yml")
    Assert-Contains (Join-Path $dshProject ".dsh\cordis.patch.yml") "# existing project patch"

    $projectRoot = Join-Path $testRoot "all-project"
    & $workflowInstaller -Agent all -ProjectDir $projectRoot -SkipCli
    Assert-File (Join-Path $projectRoot "CLAUDE.md")
    Assert-File (Join-Path $projectRoot "GEMINI.md")
    Assert-File (Join-Path $projectRoot $agentsDocName)
    Assert-File (Join-Path $projectRoot "CODEBUDDY.md")
    Assert-File (Join-Path $projectRoot ".cursor\rules\reforge.mdc")
    Assert-File (Join-Path $projectRoot ".claude\$analyzeSkillRel")
    Assert-File (Join-Path $projectRoot ".dsh\$analyzeSkillRel")
    Assert-File (Join-Path $projectRoot ".dsh\cordis.patch.reforge.yml")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\plugin.json")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\hooks.json")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\hooks\reforge-agy-stop.sh")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\rules\$agentsDocName")
    Assert-File (Join-Path $projectRoot ".agents\plugins\reforge\$analyzeSkillRel")
    Assert-File (Join-Path $projectRoot ".opencode\$analyzeSkillRel")
    Assert-File (Join-Path $projectRoot ".codebuddy\$analyzeSkillRel")
    Assert-File (Join-Path $projectRoot ".agents\$analyzeSkillRel")
    & $workflowInstaller -Agent all -ProjectDir $projectRoot -Force -SkipCli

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
        if ($case.Skills) {
            Assert-File (Join-Path $root $case.Skills)
        } else {
            Assert-Missing (Join-Path $root "skills")
        }
    }

    Write-Host "PowerShell installer tests passed"
} finally {
    $resolvedTestRoot = [IO.Path]::GetFullPath($testRoot)
    $resolvedTempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    if ($resolvedTestRoot.StartsWith($resolvedTempRoot, [StringComparison]::OrdinalIgnoreCase) -and (Test-Path -LiteralPath $resolvedTestRoot)) {
        Remove-Item -LiteralPath $resolvedTestRoot -Recurse -Force
    }
}
