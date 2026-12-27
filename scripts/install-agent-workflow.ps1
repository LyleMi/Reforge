[CmdletBinding()]
param(
    [ValidateSet("plugin", "skills-only")][string]$Mode = "plugin",
    [string]$PluginDir,
    [string]$SkillsDir,
    [string]$AgentDir,
    [switch]$SkipAgent,
    [switch]$SkipCli,
    [switch]$Force,
    [switch]$WithUnity,
    [switch]$WithGuard,
    [ValidateSet("codex", "claude", "agy", "dsh", "gemini", "opencode", "codebuddy", "cursor", "generic", "all")][string]$Agent = "codex",
    [string]$ProjectDir,
    [string]$RootDir,
    [switch]$InstallCli,
    [Alias("h", "-help")][switch]$Help
)

function Show-Usage {
    @'
Usage: scripts\install-agent-workflow.ps1 [options]

  -Mode plugin|skills-only      Installation mode (default: plugin).
  -PluginDir DIR                Exact plugin destination (codex, agy, or claude).
  -SkillsDir DIR                Exact skills parent directory.
  -AgentDir DIR                 Exact custom-agent parent directory.
  -SkipAgent                    Do not install the investigator agent.
  -SkipCli                      Do not install the Reforge CLI.
  -InstallCli                   Install the Reforge CLI (default).
  -Force                        Atomically replace an existing installation.
  -WithUnity                    Also install the optional Unity analyzer CLI.
  -WithGuard                    Also install the workflow CLI and plan/apply/verify skills.
  -Agent NAME                   Target agent: codex, claude, agy, dsh, gemini,
                                opencode, codebuddy, cursor, generic, or all.
  -ProjectDir DIR               Install project-local files into DIR.
  -RootDir DIR                  Override the selected agent's global root/config dir.
  -Help, -h, --help             Print this help and exit.
'@
}

if ($Help) {
    Show-Usage
    exit 0
}

$ErrorActionPreference = "Stop"
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = (Resolve-Path (Join-Path $scriptDir "..")).Path
$explicitPluginDir = $PluginDir
$explicitSkillsDir = $SkillsDir
$skillsDirName = "skills"
$agentsDocName = "AGENTS.md"
$analyzeSkillRel = Join-Path $skillsDirName "reforge-analyze\SKILL.md"
$codexRoot = if ($env:CODEX_HOME) { $env:CODEX_HOME } elseif ($HOME) { Join-Path $HOME ".codex" } else { throw "Cannot infer Codex home" }
if ($RootDir) { $codexRoot = $RootDir }
if (-not $PluginDir) { $PluginDir = Join-Path $codexRoot "plugins\reforge" }
if (-not $SkillsDir) { $SkillsDir = Join-Path $codexRoot $skillsDirName }
if (-not $AgentDir) { $AgentDir = Join-Path $codexRoot "agents" }

foreach ($required in @(
    ".codex-plugin\plugin.json",
    ".codex-plugin\bundle.json",
    ".claude-plugin\plugin.json",
    ".antigravity-plugin\plugin.json",
    "hooks.json",
    "hooks\hooks.json",
    "hooks\stop-common.sh",
    "hooks\json-top-field.awk",
    "hooks\json-escape.awk",
    "hooks\reforge-agy-stop.sh",
    "hooks\reforge-claude-stop.sh",
    "integrations\dsh\cordis.patch.yml",
    $analyzeSkillRel
)) {
    if (-not (Test-Path (Join-Path $repoRoot $required))) {
        throw "Missing workflow source: $required"
    }
}

function Install-DirectoryAtomic([string]$SourcePath, [string]$TargetPath) {
    $sourceResolved = (Resolve-Path $SourcePath).Path.TrimEnd('\','/')
    $parent = Split-Path -Parent $TargetPath
    $name = Split-Path -Leaf $TargetPath
    New-Item -ItemType Directory -Force -Path $parent | Out-Null
    $targetFull = [IO.Path]::GetFullPath($TargetPath).TrimEnd('\','/')
    if ([string]::Equals($sourceResolved,$targetFull,[StringComparison]::OrdinalIgnoreCase)) { Write-Host "Source and target are the same folder; leaving $targetFull unchanged"; return }
    if ((Test-Path $targetFull) -and -not $Force) { throw "Installation already exists at $targetFull. Pass -Force to update it." }
    $stage = Join-Path $parent ".$name.stage.$PID"
    $backup = Join-Path $parent ".$name.backup.$PID"
    try {
        New-Item -ItemType Directory -Path $stage | Out-Null
        Get-ChildItem -Force $sourceResolved | Copy-Item -Destination $stage -Recurse -Force
        if (Test-Path $targetFull) { Move-Item $targetFull $backup }
        Move-Item $stage $targetFull
        if (Test-Path $backup) { Remove-Item $backup -Recurse -Force }
    } catch {
        if ((Test-Path $backup) -and -not (Test-Path $targetFull)) { Move-Item $backup $targetFull }
        throw
    } finally {
        if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
    }
    Write-Host "Installed $targetFull"
}

function Get-SelectedSkills {
    $selected = @("reforge-analyze")
    if ($WithGuard) { $selected += @("reforge-plan","reforge-apply","reforge-verify") }
    $selected
}

function Get-SkillSource([string]$Name) {
    if ($Name -eq "reforge-analyze") {
        Join-Path $repoRoot "skills\reforge-analyze"
    } else {
        Join-Path $repoRoot "tools\reforge-workflow\skills\$Name"
    }
}

function Install-SkillSet([string]$DestinationParent) {
    foreach ($name in (Get-SelectedSkills)) {
        $targetSkill = Join-Path $DestinationParent $name
        $skillFile = Join-Path $targetSkill "SKILL.md"
        if ((Test-Path $targetSkill) -and -not $Force -and (Test-Path $skillFile) -and ((Get-Content $skillFile -Raw) -match "name:\s+$([regex]::Escape($name))")) {
            Write-Host "Skill already installed at $targetSkill"
        } else {
            Install-DirectoryAtomic (Get-SkillSource $name) $targetSkill
        }
    }
}

function Write-AgentInstructions([string]$TargetFile, [string]$Label) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $TargetFile) | Out-Null
    @"
# Reforge Analysis

Reforge analyzes refactoring evidence through Codebase and Dataflow analyses, diff-scoped structural checks, and architectural truth tables. Unity is an optional analyzer and the approval workflow is an optional guard.

Use the installed Reforge skills when the user asks to scan, inspect, plan, apply, or verify maintainability/refactoring work:

- ``reforge-analyze``: run ``reforge check <target>`` for diff-scoped structural/anti-gaming checks, ``reforge map <target>`` for architectural truth tables, or ``reforge analyze <target> --output json`` before broad cleanup or architecture recommendations.
- If the optional guard was explicitly installed, ``reforge-plan``, ``reforge-apply``, and ``reforge-verify`` manage its approval artifacts. They are not prerequisites for analysis.

Keep Reforge workflow artifacts durable and schema-valid. Do not add suppressions, weaken ``reforge.toml``, change thresholds, install dependencies, commit, push, or open pull requests unless the user explicitly asks.

Installed for: $Label.
"@ | Set-Content -Path $TargetFile -Encoding UTF8
}

function Write-CursorRule([string]$TargetFile) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $TargetFile) | Out-Null
    @"
---
description: Reforge evidence-driven refactoring workflow
alwaysApply: true
---
# Reforge Analysis

Use Reforge for maintainability/refactoring scans, diff-scoped checks, and approval-gated refactor workflows.

- Run ``reforge check <target>`` on changed files and ``reforge analyze <target> --output json`` before broad cleanup or architecture recommendations.
- Only when the optional guard was explicitly installed, use ``reforge-workflow`` artifact v6 commands for approval-gated changes.
- Do not edit source during planning. Edit only after an explicit approved Reforge workflow exists.
- Keep workflow artifacts durable and schema-valid.
- Do not add suppressions, weaken ``reforge.toml``, change thresholds, install dependencies, commit, push, or open pull requests unless the user explicitly asks.
"@ | Set-Content -Path $TargetFile -Encoding UTF8
}

function Install-InstructionFile([string]$TargetFile, [string]$TargetAgent) {
    if ((Test-Path $TargetFile) -and -not $Force) {
        if ((Get-Content $TargetFile -Raw) -match "Reforge (Agent Workflow|Analysis)") {
            Write-Host "Instructions already installed at $TargetFile"
            return
        }
        throw "Instructions already exist at $TargetFile. Pass -Force to update it."
    }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $TargetFile) | Out-Null
    $tmp = "$TargetFile.stage.$PID"
    if ($TargetAgent -eq "cursor") { Write-CursorRule $tmp } else { Write-AgentInstructions $tmp $TargetAgent }
    Move-Item $tmp $TargetFile -Force
    Write-Host "Installed $TargetFile"
}

function Install-DshHookExample([string]$TargetFile) {
    if ((Test-Path $TargetFile) -and -not $Force) {
        if ((Get-Content $TargetFile -Raw) -match "dsh-hooks-claude-code") {
            Write-Host "DSH hook example already installed at $TargetFile"
            return
        }
        throw "DSH hook example already exists at $TargetFile. Pass -Force to update it."
    }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $TargetFile) | Out-Null
    $tmp = "$TargetFile.stage.$PID"
    Copy-Item (Join-Path $repoRoot "integrations\dsh\cordis.patch.yml") $tmp -Force
    Move-Item $tmp $TargetFile -Force
    Write-Host "Installed $TargetFile"
}

function Copy-StopHookHelpers([string]$HooksDestDir) {
    foreach ($helper in @("stop-common.sh", "json-top-field.awk", "json-escape.awk")) {
        Copy-Item (Join-Path $repoRoot "hooks\$helper") (Join-Path $HooksDestDir $helper)
    }
}

function Install-AgyPlugin([string]$TargetPluginDir) {
    $stageSource = Join-Path ([IO.Path]::GetTempPath()) ("reforge-agy-plugin-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path (Join-Path $stageSource "hooks"), (Join-Path $stageSource "rules"), (Join-Path $stageSource $skillsDirName) | Out-Null
    Copy-Item (Join-Path $repoRoot ".antigravity-plugin\plugin.json") (Join-Path $stageSource "plugin.json")
    Copy-Item (Join-Path $repoRoot "hooks.json") (Join-Path $stageSource "hooks.json")
    Copy-StopHookHelpers (Join-Path $stageSource "hooks")
    Copy-Item (Join-Path $repoRoot "hooks\reforge-agy-stop.sh") (Join-Path $stageSource "hooks\reforge-agy-stop.sh")
    Write-AgentInstructions (Join-Path $stageSource "rules\$agentsDocName") "agy"
    foreach ($name in (Get-SelectedSkills)) {
        Copy-Item (Get-SkillSource $name) (Join-Path $stageSource "$skillsDirName\$name") -Recurse
    }
    try {
        Install-DirectoryAtomic $stageSource $TargetPluginDir
    } finally {
        if (Test-Path $stageSource) { Remove-Item $stageSource -Recurse -Force }
    }
}

function Install-ClaudePlugin([string]$TargetPluginDir) {
    $stageSource = Join-Path ([IO.Path]::GetTempPath()) ("reforge-claude-plugin-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path (Join-Path $stageSource ".claude-plugin"), (Join-Path $stageSource "hooks"), (Join-Path $stageSource $skillsDirName) | Out-Null
    Copy-Item (Join-Path $repoRoot ".claude-plugin\plugin.json") (Join-Path $stageSource ".claude-plugin\plugin.json")
    Copy-Item (Join-Path $repoRoot "hooks\hooks.json") (Join-Path $stageSource "hooks\hooks.json")
    Copy-StopHookHelpers (Join-Path $stageSource "hooks")
    Copy-Item (Join-Path $repoRoot "hooks\reforge-claude-stop.sh") (Join-Path $stageSource "hooks\reforge-claude-stop.sh")
    foreach ($name in (Get-SelectedSkills)) {
        Copy-Item (Get-SkillSource $name) (Join-Path $stageSource "$skillsDirName\$name") -Recurse
    }
    try {
        Install-DirectoryAtomic $stageSource $TargetPluginDir
    } finally {
        if (Test-Path $stageSource) { Remove-Item $stageSource -Recurse -Force }
    }
}

function Get-PortableAgentBase([string]$TargetAgent, [bool]$UseRootOverride = $true) {
    if ($ProjectDir) { return $ProjectDir }
    if ($UseRootOverride -and $RootDir) { return $RootDir }

    $envOverrides = @{
        claude = $env:CLAUDE_HOME
        agy    = $env:AGY_CONFIG_HOME
        dsh    = $env:DSH_HOME
        codex  = $env:CODEX_HOME
    }
    if ($envOverrides[$TargetAgent]) { return $envOverrides[$TargetAgent] }
    if ($TargetAgent -eq "opencode" -and $env:XDG_CONFIG_HOME) {
        return (Join-Path $env:XDG_CONFIG_HOME "opencode")
    }
    $defaultSubdirs = @{
        claude    = ".claude"
        agy       = ".gemini\config"
        dsh       = ".dsh"
        gemini    = ".gemini"
        opencode  = ".config\opencode"
        codebuddy = ".codebuddy"
        cursor    = ".cursor"
        generic   = ".agents"
        codex     = ".codex"
    }
    return (Join-Path $HOME $defaultSubdirs[$TargetAgent])
}

function Get-PortableAgentLayout([string]$TargetAgent, [string]$Base) {
    $scope = if ($ProjectDir) { "project" } else { "global" }
    $instructionPaths = @{
        "claude"         = "CLAUDE.md"
        "dsh"            = $agentsDocName
        "gemini"         = "GEMINI.md"
        "opencode"       = $agentsDocName
        "codebuddy"      = "CODEBUDDY.md"
        "cursor|global"  = "rules\reforge.mdc"
        "cursor|project" = ".cursor\rules\reforge.mdc"
        "generic"        = $agentsDocName
        "codex"          = $agentsDocName
    }
    $skillPaths = @{
        "claude|global"     = $skillsDirName
        "claude|project"    = ".claude\$skillsDirName"
        "dsh|global"        = $skillsDirName
        "dsh|project"       = ".dsh\$skillsDirName"
        "opencode|global"   = $skillsDirName
        "opencode|project"  = ".opencode\$skillsDirName"
        "codebuddy|global"  = $skillsDirName
        "codebuddy|project" = ".codebuddy\$skillsDirName"
        "generic|global"    = $skillsDirName
        "generic|project"   = ".agents\$skillsDirName"
        "codex|global"      = $skillsDirName
        "codex|project"     = ".agents\$skillsDirName"
    }
    $instructionKey = if ($TargetAgent -eq "cursor") { "$TargetAgent|$scope" } else { $TargetAgent }
    $skillKey = "$TargetAgent|$scope"
    [pscustomobject]@{
        Instructions = Join-Path $Base $instructionPaths[$instructionKey]
        Skills = if ($skillPaths.ContainsKey($skillKey)) { Join-Path $Base $skillPaths[$skillKey] } else { $null }
    }
}

function Install-AgyAgent([bool]$AllowExplicit) {
    $base = Get-PortableAgentBase "agy" $AllowExplicit
    if ($ProjectDir) {
        if ($Mode -eq "plugin") {
            Install-AgyPlugin (Join-Path $ProjectDir ".agents\plugins\reforge")
        } else {
            Install-InstructionFile (Join-Path $ProjectDir $agentsDocName) "agy"
            Install-SkillSet (Join-Path $ProjectDir ".agents\$skillsDirName")
        }
        return
    }

    if ($Mode -eq "plugin") {
        $targetPlugin = if ($AllowExplicit -and $explicitPluginDir) { $explicitPluginDir } else { Join-Path $base "plugins\reforge" }
        Install-AgyPlugin $targetPlugin
    } else {
        $targetSkills = if ($AllowExplicit -and $explicitSkillsDir) { $explicitSkillsDir } else { Join-Path $base $skillsDirName }
        Install-SkillSet $targetSkills
    }
}

function Install-PortableAgent([string]$TargetAgent, [bool]$AllowExplicit = $false) {
    if ($TargetAgent -eq "agy") {
        Install-AgyAgent $AllowExplicit
        return
    }
    if ($TargetAgent -eq "claude" -and $AllowExplicit -and $explicitPluginDir -and -not $ProjectDir -and $Mode -eq "plugin") {
        Install-ClaudePlugin $explicitPluginDir
        return
    }

    $base = Get-PortableAgentBase $TargetAgent $AllowExplicit
    $layout = Get-PortableAgentLayout $TargetAgent $base

    Install-InstructionFile $layout.Instructions $TargetAgent
    if ($layout.Skills) { Install-SkillSet $layout.Skills }

    if ($TargetAgent -eq "dsh") {
        if ($ProjectDir) {
            Install-DshHookExample (Join-Path $ProjectDir ".dsh\cordis.patch.reforge.yml")
        } else {
            Install-DshHookExample (Join-Path $base "cordis.patch.reforge.yml")
        }
    }
}

if ($Agent -eq "all") {
    foreach ($targetAgent in @("claude","codex","agy","dsh","gemini","opencode","codebuddy","cursor","generic")) {
        Install-PortableAgent $targetAgent $false
    }
} elseif ($Agent -ne "codex" -or $ProjectDir) {
    Install-PortableAgent $Agent $true
} else {
if ($Mode -eq "plugin") {
    $stageSource = Join-Path ([IO.Path]::GetTempPath()) "reforge-plugin-source-$PID"
    New-Item -ItemType Directory -Force -Path (Join-Path $stageSource ".codex-plugin"),(Join-Path $stageSource $skillsDirName),(Join-Path $stageSource ".codex\agents") | Out-Null
    Copy-Item (Join-Path $repoRoot ".codex-plugin\plugin.json") (Join-Path $stageSource ".codex-plugin\plugin.json")
    Copy-Item (Join-Path $repoRoot ".codex-plugin\bundle.json") (Join-Path $stageSource ".codex-plugin\bundle.json")
    foreach ($name in (Get-SelectedSkills)) { Copy-Item (Get-SkillSource $name) (Join-Path $stageSource "$skillsDirName\$name") -Recurse }
    if (-not $SkipAgent) { Copy-Item (Join-Path $repoRoot "tools\reforge-workflow\agents\reforge-investigator.toml") (Join-Path $stageSource ".codex\agents\") }
    try { Install-DirectoryAtomic $stageSource $PluginDir } finally { if (Test-Path $stageSource) { Remove-Item $stageSource -Recurse -Force } }
} else {
    foreach ($name in (Get-SelectedSkills)) { Install-DirectoryAtomic (Get-SkillSource $name) (Join-Path $SkillsDir $name) }
    if (-not $SkipAgent) { New-Item -ItemType Directory -Force -Path $AgentDir | Out-Null; $target=Join-Path $AgentDir "reforge-investigator.toml"; if((Test-Path $target)-and -not $Force){throw "Agent already exists at $target. Pass -Force to update it."}; Copy-Item (Join-Path $repoRoot "tools\reforge-workflow\agents\reforge-investigator.toml") "$target.stage" -Force; Move-Item "$target.stage" $target -Force }
}
}
if (-not $SkipCli) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw "cargo is required; pass -SkipCli to omit the CLI" }
    $packages = @("reforge")
    if ($WithUnity) { $packages += "reforge-unity" }
    if ($WithGuard) { $packages += "reforge-workflow" }
    foreach ($package in $packages) {
        & cargo install --path (Join-Path $repoRoot "tools/$package") --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo install failed for $package" }
    }
}
