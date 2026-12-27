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

  -Mode plugin|skills-only      Installation mode (default: plugin for codex
                                and agy; opt-in plugin for claude).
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

if ($SkipCli -and $InstallCli) {
    throw "Cannot specify both -SkipCli and -InstallCli"
}
$shouldInstallCli = $true
if ($SkipCli) {
    $shouldInstallCli = $false
} elseif ($PSBoundParameters.ContainsKey("InstallCli")) {
    $shouldInstallCli = [bool]$InstallCli
}

$explicitMode = $PSBoundParameters.ContainsKey("Mode")
if ($PluginDir -and $Mode -eq "skills-only") {
    throw "Cannot combine -PluginDir with -Mode skills-only"
}

$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = (Resolve-Path (Join-Path $scriptDir "..")).Path
$explicitPluginDir = $PluginDir
$explicitSkillsDir = $SkillsDir
$explicitAgentDir = $AgentDir
$skillsDirName = "skills"
$agentsDocName = "AGENTS.md"
$analyzeSkillRel = Join-Path $skillsDirName "reforge-analyze\SKILL.md"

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
    "hooks\reforge-stop.ps1",
    "integrations\dsh\cordis.patch.yml",
    $analyzeSkillRel
)) {
    if (-not (Test-Path -LiteralPath (Join-Path $repoRoot $required))) {
        throw "Missing workflow source: $required"
    }
}

function Write-Utf8NoBomFile([string]$Path, [string]$Content) {
    $parent = Split-Path -Parent $Path
    if ($parent -and -not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    [System.IO.File]::WriteAllText($Path, $Content, $utf8NoBom)
}

function New-UniqueStageName([string]$Prefix) {
    return "${Prefix}." + [System.IO.Path]::GetRandomFileName()
}

function Install-DirectoryAtomic([string]$SourcePath, [string]$TargetPath) {
    $sourceResolved = (Resolve-Path -LiteralPath $SourcePath).Path.TrimEnd('\', '/')
    $parent = Split-Path -Parent $TargetPath
    $name = Split-Path -Leaf $TargetPath
    New-Item -ItemType Directory -Force -Path $parent | Out-Null
    $targetFull = [System.IO.Path]::GetFullPath($TargetPath).TrimEnd('\', '/')
    if ([string]::Equals($sourceResolved, $targetFull, [StringComparison]::OrdinalIgnoreCase)) {
        Write-Host "Source and target are the same folder; leaving $targetFull unchanged"
        return
    }
    if ((Test-Path -LiteralPath $targetFull) -and -not $Force) {
        throw "Installation already exists at $targetFull. Pass -Force to update it."
    }
    $stage = Join-Path $parent (New-UniqueStageName ".$name.stage")
    $backup = Join-Path $parent (New-UniqueStageName ".$name.backup")
    try {
        New-Item -ItemType Directory -Path $stage | Out-Null
        Get-ChildItem -LiteralPath $sourceResolved -Force | Copy-Item -Destination $stage -Recurse -Force
        if (Test-Path -LiteralPath $targetFull) {
            Move-Item -LiteralPath $targetFull -Destination $backup
        }
        Move-Item -LiteralPath $stage -Destination $targetFull
        if (Test-Path -LiteralPath $backup) {
            Remove-Item -LiteralPath $backup -Recurse -Force
        }
    } catch {
        if ((Test-Path -LiteralPath $backup) -and -not (Test-Path -LiteralPath $targetFull)) {
            Move-Item -LiteralPath $backup -Destination $targetFull
        }
        throw
    } finally {
        if (Test-Path -LiteralPath $stage) {
            Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
    Write-Host "Installed $targetFull"
}

function Get-SelectedSkills {
    $selected = @("reforge-analyze")
    if ($WithGuard) { $selected += @("reforge-plan", "reforge-apply", "reforge-verify") }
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
        if ((Test-Path -LiteralPath $targetSkill) -and -not $Force -and (Test-Path -LiteralPath $skillFile) -and ((Get-Content -LiteralPath $skillFile -Raw) -match "name:\s+$([regex]::Escape($name))")) {
            Write-Host "Skill already installed at $targetSkill"
        } else {
            Install-DirectoryAtomic (Get-SkillSource $name) $targetSkill
        }
    }
}

function Write-AgentInstructions([string]$TargetFile, [string]$Label) {
    $content = @"
# Reforge Analysis

Reforge analyzes refactoring evidence through Codebase and Dataflow analyses, diff-scoped structural checks, and architectural truth tables. Unity is an optional analyzer and the approval workflow is an optional guard.

Use the installed Reforge skills when the user asks to scan, inspect, plan, apply, or verify maintainability/refactoring work:

- ``reforge-analyze``: run ``reforge check <target>`` for diff-scoped structural/anti-gaming checks, ``reforge map <target>`` for architectural truth tables, or ``reforge analyze <target> --output json`` before broad cleanup or architecture recommendations.
- If the optional guard was explicitly installed, ``reforge-plan``, ``reforge-apply``, and ``reforge-verify`` manage its approval artifacts. They are not prerequisites for analysis.

Keep Reforge workflow artifacts durable and schema-valid. Do not add suppressions, weaken ``reforge.toml``, change thresholds, install dependencies, commit, push, or open pull requests unless the user explicitly asks.

Installed for: $Label.
"@
    Write-Utf8NoBomFile $TargetFile ($content.Replace("`r`n", "`n") + "`n")
}

function Write-CursorRule([string]$TargetFile) {
    $content = @"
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
"@
    Write-Utf8NoBomFile $TargetFile ($content.Replace("`r`n", "`n") + "`n")
}

function Install-InstructionFile([string]$TargetFile, [string]$TargetAgent) {
    if ((Test-Path -LiteralPath $TargetFile) -and -not $Force) {
        if ((Get-Content -LiteralPath $TargetFile -Raw) -match "Reforge (Agent Workflow|Analysis)") {
            Write-Host "Instructions already installed at $TargetFile"
            return
        }
        throw "Instructions already exist at $TargetFile. Pass -Force to update it."
    }
    $parent = Split-Path -Parent $TargetFile
    New-Item -ItemType Directory -Force -Path $parent | Out-Null
    $tmp = Join-Path $parent (New-UniqueStageName ("." + (Split-Path -Leaf $TargetFile) + ".stage"))
    try {
        if ($TargetAgent -eq "cursor") { Write-CursorRule $tmp } else { Write-AgentInstructions $tmp $TargetAgent }
        Move-Item -LiteralPath $tmp -Destination $TargetFile -Force
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }
    }
    Write-Host "Installed $TargetFile"
}

function Install-DshHookExample([string]$TargetFile) {
    if ((Test-Path -LiteralPath $TargetFile) -and -not $Force) {
        if ((Get-Content -LiteralPath $TargetFile -Raw) -match "dsh-hooks-claude-code") {
            Write-Host "DSH hook example already installed at $TargetFile"
            return
        }
        throw "DSH hook example already exists at $TargetFile. Pass -Force to update it."
    }
    $parent = Split-Path -Parent $TargetFile
    New-Item -ItemType Directory -Force -Path $parent | Out-Null
    $tmp = Join-Path $parent (New-UniqueStageName ("." + (Split-Path -Leaf $TargetFile) + ".stage"))
    try {
        Copy-Item -LiteralPath (Join-Path $repoRoot "integrations\dsh\cordis.patch.yml") -Destination $tmp -Force
        Move-Item -LiteralPath $tmp -Destination $TargetFile -Force
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }
    }
    Write-Host "Installed $TargetFile"
}

function Copy-StopHookHelpers([string]$HooksDestDir) {
    foreach ($helper in @("stop-common.sh", "json-top-field.awk", "json-escape.awk", "reforge-stop.ps1")) {
        Copy-Item -LiteralPath (Join-Path $repoRoot "hooks\$helper") -Destination (Join-Path $HooksDestDir $helper)
    }
}

function Write-AgyHooksJson([string]$DestPath, [string]$TargetPluginDir, [bool]$IsProjectLocal) {
    $command = if ($IsProjectLocal) {
        "powershell.exe -NoProfile -ExecutionPolicy Bypass -Command `"`$r = if (`$env:PLUGIN_ROOT) { `$env:PLUGIN_ROOT } else { '.' }; & (Join-Path `$r 'hooks\reforge-stop.ps1') -Agent agy`""
    } else {
        $targetFull = [System.IO.Path]::GetFullPath($TargetPluginDir).TrimEnd('\', '/')
        $hookScript = Join-Path $targetFull "hooks\reforge-stop.ps1"
        "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$hookScript`" -Agent agy"
    }
    $hooksObj = [ordered]@{
        "reforge-check" = [ordered]@{
            Stop = @(
                [ordered]@{
                    type    = "command"
                    command = $command
                    timeout = 30
                }
            )
        }
    }
    $json = ($hooksObj | ConvertTo-Json -Depth 6).Replace("`r`n", "`n") + "`n"
    Write-Utf8NoBomFile $DestPath $json
}

function Write-ClaudeHooksJson([string]$DestPath) {
    $hooksObj = [ordered]@{
        description = "Run Reforge diff-scoped structural and anti-gaming checks before ending a turn"
        hooks       = [ordered]@{
            Stop = @(
                [ordered]@{
                    hooks = @(
                        [ordered]@{
                            type    = "command"
                            command = 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "${CLAUDE_PLUGIN_ROOT}/hooks/reforge-stop.ps1" -Agent claude'
                            timeout = 30
                        }
                    )
                }
            )
        }
    }
    $json = ($hooksObj | ConvertTo-Json -Depth 8).Replace("`r`n", "`n") + "`n"
    Write-Utf8NoBomFile $DestPath $json
}

function Install-AgyPlugin([string]$TargetPluginDir, [bool]$IsProjectLocal = $false) {
    $stageSource = Join-Path ([System.IO.Path]::GetTempPath()) (New-UniqueStageName "reforge-agy-plugin")
    try {
        New-Item -ItemType Directory -Force -Path (Join-Path $stageSource "hooks"), (Join-Path $stageSource "rules"), (Join-Path $stageSource $skillsDirName) | Out-Null
        Copy-Item -LiteralPath (Join-Path $repoRoot ".antigravity-plugin\plugin.json") -Destination (Join-Path $stageSource "plugin.json")
        Write-AgyHooksJson (Join-Path $stageSource "hooks.json") $TargetPluginDir $IsProjectLocal
        Copy-StopHookHelpers (Join-Path $stageSource "hooks")
        Copy-Item -LiteralPath (Join-Path $repoRoot "hooks\reforge-agy-stop.sh") -Destination (Join-Path $stageSource "hooks\reforge-agy-stop.sh")
        Write-AgentInstructions (Join-Path $stageSource "rules\$agentsDocName") "agy"
        foreach ($name in (Get-SelectedSkills)) {
            Copy-Item -LiteralPath (Get-SkillSource $name) -Destination (Join-Path $stageSource "$skillsDirName\$name") -Recurse
        }
        Install-DirectoryAtomic $stageSource $TargetPluginDir
    } finally {
        if (Test-Path -LiteralPath $stageSource) {
            Remove-Item -LiteralPath $stageSource -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

function Install-ClaudePlugin([string]$TargetPluginDir) {
    $stageSource = Join-Path ([System.IO.Path]::GetTempPath()) (New-UniqueStageName "reforge-claude-plugin")
    try {
        New-Item -ItemType Directory -Force -Path (Join-Path $stageSource ".claude-plugin"), (Join-Path $stageSource "hooks"), (Join-Path $stageSource $skillsDirName) | Out-Null
        Copy-Item -LiteralPath (Join-Path $repoRoot ".claude-plugin\plugin.json") -Destination (Join-Path $stageSource ".claude-plugin\plugin.json")
        Write-ClaudeHooksJson (Join-Path $stageSource "hooks\hooks.json")
        Copy-StopHookHelpers (Join-Path $stageSource "hooks")
        Copy-Item -LiteralPath (Join-Path $repoRoot "hooks\reforge-claude-stop.sh") -Destination (Join-Path $stageSource "hooks\reforge-claude-stop.sh")
        foreach ($name in (Get-SelectedSkills)) {
            Copy-Item -LiteralPath (Get-SkillSource $name) -Destination (Join-Path $stageSource "$skillsDirName\$name") -Recurse
        }
        Install-DirectoryAtomic $stageSource $TargetPluginDir
    } finally {
        if (Test-Path -LiteralPath $stageSource) {
            Remove-Item -LiteralPath $stageSource -Recurse -Force -ErrorAction SilentlyContinue
        }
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
    if (-not $HOME) { throw "Cannot infer HOME directory for $TargetAgent" }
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
        Skills       = if ($skillPaths.ContainsKey($skillKey)) { Join-Path $Base $skillPaths[$skillKey] } else { $null }
    }
}

function Install-CodexGlobal([bool]$AllowExplicit) {
    $codexBase = Get-PortableAgentBase "codex" $AllowExplicit
    $targetPlugin = if ($AllowExplicit -and $explicitPluginDir) { $explicitPluginDir } else { Join-Path $codexBase "plugins\reforge" }
    $targetSkills = if ($AllowExplicit -and $explicitSkillsDir) { $explicitSkillsDir } else { Join-Path $codexBase $skillsDirName }
    $targetAgents = if ($AllowExplicit -and $explicitAgentDir) { $explicitAgentDir } else { Join-Path $codexBase "agents" }

    if ($Mode -eq "plugin") {
        $stageSource = Join-Path ([System.IO.Path]::GetTempPath()) (New-UniqueStageName "reforge-codex-plugin")
        try {
            New-Item -ItemType Directory -Force -Path (Join-Path $stageSource ".codex-plugin"), (Join-Path $stageSource $skillsDirName), (Join-Path $stageSource ".codex\agents") | Out-Null
            Copy-Item -LiteralPath (Join-Path $repoRoot ".codex-plugin\plugin.json") -Destination (Join-Path $stageSource ".codex-plugin\plugin.json")
            Copy-Item -LiteralPath (Join-Path $repoRoot ".codex-plugin\bundle.json") -Destination (Join-Path $stageSource ".codex-plugin\bundle.json")
            foreach ($name in (Get-SelectedSkills)) {
                Copy-Item -LiteralPath (Get-SkillSource $name) -Destination (Join-Path $stageSource "$skillsDirName\$name") -Recurse
            }
            if (-not $SkipAgent) {
                Copy-Item -LiteralPath (Join-Path $repoRoot "tools\reforge-workflow\agents\reforge-investigator.toml") -Destination (Join-Path $stageSource ".codex\agents\")
            }
            Install-DirectoryAtomic $stageSource $targetPlugin
        } finally {
            if (Test-Path -LiteralPath $stageSource) {
                Remove-Item -LiteralPath $stageSource -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
    } else {
        foreach ($name in (Get-SelectedSkills)) {
            Install-DirectoryAtomic (Get-SkillSource $name) (Join-Path $targetSkills $name)
        }
        if (-not $SkipAgent) {
            New-Item -ItemType Directory -Force -Path $targetAgents | Out-Null
            $target = Join-Path $targetAgents "reforge-investigator.toml"
            if ((Test-Path -LiteralPath $target) -and -not $Force) {
                throw "Agent already exists at $target. Pass -Force to update it."
            }
            $stageFile = Join-Path $targetAgents (New-UniqueStageName ".reforge-investigator.toml.stage")
            try {
                Copy-Item -LiteralPath (Join-Path $repoRoot "tools\reforge-workflow\agents\reforge-investigator.toml") -Destination $stageFile -Force
                Move-Item -LiteralPath $stageFile -Destination $target -Force
            } finally {
                if (Test-Path -LiteralPath $stageFile) {
                    Remove-Item -LiteralPath $stageFile -Force -ErrorAction SilentlyContinue
                }
            }
            Write-Host "Installed $target"
        }
    }
}

function Install-AgyAgent([bool]$AllowExplicit) {
    $base = Get-PortableAgentBase "agy" $AllowExplicit
    if ($ProjectDir) {
        if ($Mode -eq "plugin") {
            Install-AgyPlugin (Join-Path $ProjectDir ".agents\plugins\reforge") $true
        } else {
            Install-InstructionFile (Join-Path $ProjectDir $agentsDocName) "agy"
            Install-SkillSet (Join-Path $ProjectDir ".agents\$skillsDirName")
        }
        return
    }

    if ($Mode -eq "plugin") {
        $targetPlugin = if ($AllowExplicit -and $explicitPluginDir) { $explicitPluginDir } else { Join-Path $base "plugins\reforge" }
        Install-AgyPlugin $targetPlugin $false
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
    if ($TargetAgent -eq "codex" -and -not $ProjectDir) {
        Install-CodexGlobal $AllowExplicit
        return
    }

    $base = Get-PortableAgentBase $TargetAgent $AllowExplicit

    if ($TargetAgent -eq "claude" -and $AllowExplicit -and -not $ProjectDir -and $Mode -eq "plugin") {
        if ($explicitPluginDir) {
            Install-ClaudePlugin $explicitPluginDir
            return
        }
        if ($explicitMode) {
            Install-ClaudePlugin (Join-Path $base "plugins\reforge")
            return
        }
    }

    $layout = Get-PortableAgentLayout $TargetAgent $base
    $skillsTarget = $layout.Skills
    if (-not $ProjectDir -and $AllowExplicit -and $explicitSkillsDir -and $skillsTarget) {
        $skillsTarget = $explicitSkillsDir
    }

    Install-InstructionFile $layout.Instructions $TargetAgent
    if ($skillsTarget) { Install-SkillSet $skillsTarget }

    if ($TargetAgent -eq "dsh") {
        if ($ProjectDir) {
            Install-DshHookExample (Join-Path $ProjectDir ".dsh\cordis.patch.reforge.yml")
        } else {
            Install-DshHookExample (Join-Path $base "cordis.patch.reforge.yml")
        }
    }
}

if ($Agent -eq "all") {
    foreach ($targetAgent in @("claude", "codex", "agy", "dsh", "gemini", "opencode", "codebuddy", "cursor", "generic")) {
        Install-PortableAgent $targetAgent $false
    }
} else {
    Install-PortableAgent $Agent $true
}

if ($shouldInstallCli) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw "cargo is required; pass -SkipCli to omit the CLI" }
    $packages = @("reforge")
    if ($WithUnity) { $packages += "reforge-unity" }
    if ($WithGuard) { $packages += "reforge-workflow" }
    foreach ($package in $packages) {
        & cargo install --path (Join-Path $repoRoot "tools/$package") --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo install failed for $package" }
    }
}
