[CmdletBinding()]
param(
    [ValidateSet("plugin", "skills-only")][string]$Mode = "plugin",
    [string]$PluginDir,
    [string]$SkillsDir,
    [switch]$SkipCli,
    [switch]$Force,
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
  -SkipCli                      Do not install the Reforge CLI.
  -InstallCli                   Install the Reforge CLI (default).
  -Force                        Atomically replace an existing installation.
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
$skillsDirName = "skills"
$agentsDocName = "AGENTS.md"
$analyzeSkillRel = Join-Path $skillsDirName "reforge-analyze\SKILL.md"
$startMarker = "<!-- reforge:start -->"
$endMarker = "<!-- reforge:end -->"

foreach ($required in @(
    ".codex-plugin\plugin.json",
    ".codex-plugin\bundle.json",
    ".claude-plugin\plugin.json",
    ".claude-plugin\marketplace.json",
    ".antigravity-plugin\plugin.json",
    "hooks.json",
    "hooks\hooks.json",
    "hooks\dsh-hooks.json",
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

function Install-SkillSet([string]$DestinationParent) {
    $targetSkill = Join-Path $DestinationParent "reforge-analyze"
    $skillFile = Join-Path $targetSkill "SKILL.md"
    if ((Test-Path -LiteralPath $targetSkill) -and -not $Force -and (Test-Path -LiteralPath $skillFile) -and ((Get-Content -LiteralPath $skillFile -Raw) -match "name:\s+reforge-analyze")) {
        Write-Host "Skill already installed at $targetSkill"
    } else {
        Install-DirectoryAtomic (Join-Path $repoRoot "skills\reforge-analyze") $targetSkill
    }
}

$managedHeading = "# Reforge Code Quality Guardrail"

function Get-ManagedBlock([string]$Label) {
    $content = @"
$startMarker
$managedHeading

Reforge prevents architectural drift, duplicated logic, and test/config gaming through deterministic Codebase and Dataflow analyses, diff-scoped structural checks, and architectural truth tables.

Use the installed ``reforge-analyze`` skill when scanning, inspecting, or refactoring code:

- Run ``reforge check <target>`` (or ``--staged`` / ``--diff <ref>``) before finishing or committing to catch structural regressions and anti-gaming patterns (``config_tampering``, ``test_weakening``, ``coverage_regression``).
- Run ``reforge map <target>`` for deterministic architectural truth tables with coverage receipts, or ``reforge analyze <target> --output json`` before broad cleanup or architecture recommendations.
- Read ``coverage`` and ``suppression`` (including any ``unused_config_suppressions``) before interpreting zero findings.
- Do not add suppressions, weaken or delete ``reforge.toml``, alter thresholds, line-golf, swallow errors, add bare waivers, or weaken/skip tests unless the user explicitly asks.

Installed for: $Label.
$endMarker
"@
    return $content.Replace("`r`n", "`n")
}

function Write-CursorRule([string]$TargetFile) {
    $content = @"
---
description: Reforge evidence-driven code quality guardrails
alwaysApply: true
---
$startMarker
$managedHeading

Use Reforge for diff-scoped structural review, architectural maps, and repository-scale Codebase/Dataflow analysis:

- Run ``reforge check <target>`` on changed files before finishing or committing, ``reforge map <target>`` for architectural orientation, and ``reforge analyze <target> --output json`` before broad cleanup or architecture recommendations.
- Treat advisory findings as inspection prompts, not a blind zero-issue loop. Never clear findings by line-golfing, swallowing errors, adding bare waivers, slicing code into trivial pass-through wrappers, or skipping/weakening/deleting tests.
- Read ``coverage`` and ``suppression`` (including any ``unused_config_suppressions``) before interpreting zero findings.
- Do not add suppressions, weaken or delete ``reforge.toml``, change thresholds, install dependencies, commit, push, or open pull requests unless the user explicitly asks.
$endMarker
"@
    Write-Utf8NoBomFile $TargetFile ($content.Replace("`r`n", "`n") + "`n")
}

function Upsert-ManagedInstructionFile([string]$TargetFile, [string]$TargetAgent) {
    $block = Get-ManagedBlock $TargetAgent
    $parent = Split-Path -Parent $TargetFile
    New-Item -ItemType Directory -Force -Path $parent | Out-Null

    $finalText = ""
    if (-not (Test-Path -LiteralPath $TargetFile -PathType Leaf)) {
        $finalText = $block + "`n"
    } else {
        $existing = (Get-Content -LiteralPath $TargetFile -Raw)
        if ($null -eq $existing) { $existing = "" }
        $normalized = $existing.Replace("`r`n", "`n")
        $startIdx = $normalized.IndexOf($startMarker, [StringComparison]::Ordinal)
        $endIdx = if ($startIdx -ge 0) { $normalized.IndexOf($endMarker, $startIdx + $startMarker.Length, [StringComparison]::Ordinal) } else { -1 }

        if ($startIdx -ge 0 -and $endIdx -gt $startIdx) {
            $before = $normalized.Substring(0, $startIdx)
            $after = $normalized.Substring($endIdx + $endMarker.Length)
            $finalText = $before + $block + $after
            if (-not $finalText.EndsWith("`n")) { $finalText += "`n" }
        } else {
            if ($normalized.Length -eq 0) {
                $finalText = $block + "`n"
            } elseif ($normalized.EndsWith("`n`n")) {
                $finalText = $normalized + $block + "`n"
            } elseif ($normalized.EndsWith("`n")) {
                $finalText = $normalized + "`n" + $block + "`n"
            } else {
                $finalText = $normalized + "`n`n" + $block + "`n"
            }
        }
    }

    $tmp = Join-Path $parent (New-UniqueStageName ("." + (Split-Path -Leaf $TargetFile) + ".stage"))
    try {
        Write-Utf8NoBomFile $tmp $finalText
        Move-Item -LiteralPath $tmp -Destination $TargetFile -Force
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }
    }
    Write-Host "Installed $TargetFile"
}

function Install-InstructionFile([string]$TargetFile, [string]$TargetAgent) {
    if ($TargetAgent -eq "cursor") {
        if ((Test-Path -LiteralPath $TargetFile) -and -not $Force) {
            if ((Get-Content -LiteralPath $TargetFile -Raw) -match "Reforge (Agent Workflow|Analysis|Code Quality Guardrail)") {
                Write-Host "Instructions already installed at $TargetFile"
                return
            }
            throw "Instructions already exist at $TargetFile. Pass -Force to update it."
        }
        $parent = Split-Path -Parent $TargetFile
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
        $tmp = Join-Path $parent (New-UniqueStageName ("." + (Split-Path -Leaf $TargetFile) + ".stage"))
        try {
            Write-CursorRule $tmp
            Move-Item -LiteralPath $tmp -Destination $TargetFile -Force
        } finally {
            if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }
        }
        Write-Host "Installed $TargetFile"
        return
    }
    Upsert-ManagedInstructionFile $TargetFile $TargetAgent
}

function Install-DshHookBundle([string]$DshRoot) {
    $hooksDir = Join-Path $DshRoot "hooks"
    New-Item -ItemType Directory -Force -Path $hooksDir | Out-Null
    $dshRootAbs = [System.IO.Path]::GetFullPath($DshRoot).TrimEnd('\', '/')
    $hooksDest = Join-Path $dshRootAbs "hooks\dsh-hooks.json"

    $hooksTmp = Join-Path $hooksDir (New-UniqueStageName ".dsh-hooks.json.stage")
    try {
        Copy-Item -LiteralPath (Join-Path $repoRoot "hooks\dsh-hooks.json") -Destination $hooksTmp -Force
        Move-Item -LiteralPath $hooksTmp -Destination $hooksDest -Force
    } finally {
        if (Test-Path -LiteralPath $hooksTmp) { Remove-Item -LiteralPath $hooksTmp -Force -ErrorAction SilentlyContinue }
    }

    $targetFile = Join-Path $dshRootAbs "cordis.patch.reforge.yml"
    if ((Test-Path -LiteralPath $targetFile) -and -not $Force) {
        $existingDsh = Get-Content -LiteralPath $targetFile -Raw
        if ($existingDsh -match "dsh-hooks-claude-code" -and $existingDsh -notmatch "__REFORGE_DSH_") {
            Write-Host "DSH hook example already installed at $targetFile"
            return
        }
        if ($existingDsh -notmatch "dsh-hooks-claude-code") {
            throw "DSH hook example already exists at $targetFile. Pass -Force to update it."
        }
    }

    $hooksPosix = $hooksDest.Replace("\", "/")
    $rootPosix = $dshRootAbs.Replace("\", "/")
    $template = (Get-Content -LiteralPath (Join-Path $repoRoot "integrations\dsh\cordis.patch.yml") -Raw).Replace("`r`n", "`n")
    $rendered = $template.Replace("__REFORGE_DSH_HOOKS_CONFIG__", $hooksPosix).Replace("__REFORGE_DSH_PLUGIN_ROOT__", $rootPosix)

    $tmp = Join-Path $dshRootAbs (New-UniqueStageName ".cordis.patch.reforge.yml.stage")
    try {
        Write-Utf8NoBomFile $tmp $rendered
        Move-Item -LiteralPath $tmp -Destination $targetFile -Force
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }
    }
    Write-Host "Installed $targetFile"
}

function Install-AgyPlugin([string]$TargetPluginDir) {
    $stageSource = Join-Path ([System.IO.Path]::GetTempPath()) (New-UniqueStageName "reforge-agy-plugin")
    try {
        New-Item -ItemType Directory -Force -Path (Join-Path $stageSource "rules"), (Join-Path $stageSource $skillsDirName) | Out-Null
        Copy-Item -LiteralPath (Join-Path $repoRoot ".antigravity-plugin\plugin.json") -Destination (Join-Path $stageSource "plugin.json")
        Copy-Item -LiteralPath (Join-Path $repoRoot "hooks.json") -Destination (Join-Path $stageSource "hooks.json")
        Write-Utf8NoBomFile (Join-Path $stageSource "rules\$agentsDocName") ((Get-ManagedBlock "agy") + "`n")
        Copy-Item -LiteralPath (Join-Path $repoRoot "skills\reforge-analyze") -Destination (Join-Path $stageSource "$skillsDirName\reforge-analyze") -Recurse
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
        Copy-Item -LiteralPath (Join-Path $repoRoot "hooks\hooks.json") -Destination (Join-Path $stageSource "hooks\hooks.json")
        Copy-Item -LiteralPath (Join-Path $repoRoot "skills\reforge-analyze") -Destination (Join-Path $stageSource "$skillsDirName\reforge-analyze") -Recurse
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

    if ($Mode -eq "plugin") {
        $stageSource = Join-Path ([System.IO.Path]::GetTempPath()) (New-UniqueStageName "reforge-codex-plugin")
        try {
            New-Item -ItemType Directory -Force -Path (Join-Path $stageSource ".codex-plugin"), (Join-Path $stageSource $skillsDirName) | Out-Null
            Copy-Item -LiteralPath (Join-Path $repoRoot ".codex-plugin\plugin.json") -Destination (Join-Path $stageSource ".codex-plugin\plugin.json")
            Copy-Item -LiteralPath (Join-Path $repoRoot ".codex-plugin\bundle.json") -Destination (Join-Path $stageSource ".codex-plugin\bundle.json")
            Copy-Item -LiteralPath (Join-Path $repoRoot "skills\reforge-analyze") -Destination (Join-Path $stageSource "$skillsDirName\reforge-analyze") -Recurse
            Install-DirectoryAtomic $stageSource $targetPlugin
        } finally {
            if (Test-Path -LiteralPath $stageSource) {
                Remove-Item -LiteralPath $stageSource -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
    } else {
        Install-DirectoryAtomic (Join-Path $repoRoot "skills\reforge-analyze") (Join-Path $targetSkills "reforge-analyze")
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
            Install-DshHookBundle (Join-Path $ProjectDir ".dsh")
        } else {
            Install-DshHookBundle $base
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
    & cargo install --path (Join-Path $repoRoot "tools/reforge") --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo install failed for reforge" }
}
