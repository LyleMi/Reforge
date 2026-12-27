# Quote-aware extra-args & gate-rule parsing helpers for Windows Reforge GitHub Action.

function Step-NormalExtraChar {
    param(
        [string]$Raw,
        [int]$Index,
        [hashtable]$Parser
    )
    $ch = $Raw[$Index]
    if ([char]::IsWhiteSpace($ch)) {
        if ($Parser.HasToken) {
            [void]$Parser.Result.Add($Parser.Token.ToString())
            [void]$Parser.Token.Clear()
            $Parser.HasToken = $false
        }
        return $Index
    }
    if ($ch -eq "'") {
        $Parser.State = "single"
        $Parser.HasToken = $true
        return $Index
    }
    if ($ch -eq '"') {
        $Parser.State = "double"
        $Parser.HasToken = $true
        return $Index
    }
    $nextIdx = $Index + 1
    if ($ch -eq '\' -and $nextIdx -lt $Raw.Length -and $Raw[$nextIdx] -in @('"', "'", ' ')) {
        [void]$Parser.Token.Append($Raw[$nextIdx])
        $Parser.HasToken = $true
        return $nextIdx
    }
    [void]$Parser.Token.Append($ch)
    $Parser.HasToken = $true
    return $Index
}

function Step-DoubleExtraChar {
    param(
        [string]$Raw,
        [int]$Index,
        [hashtable]$Parser
    )
    $ch = $Raw[$Index]
    if ($ch -eq '"') {
        $Parser.State = "normal"
        return $Index
    }
    $nextIdx = $Index + 1
    if ($ch -eq '\' -and $nextIdx -lt $Raw.Length -and $Raw[$nextIdx] -in @('"', '\')) {
        [void]$Parser.Token.Append($Raw[$nextIdx])
        return $nextIdx
    }
    [void]$Parser.Token.Append($ch)
    return $Index
}

function Split-ExtraArgs {
    param([string]$Raw)
    if ([string]::IsNullOrWhiteSpace($Raw)) { return ,@() }
    $parser = @{
        State    = "normal"
        Token    = (New-Object System.Text.StringBuilder)
        HasToken = $false
        Result   = (New-Object System.Collections.Generic.List[string])
    }
    for ($i = 0; $i -lt $Raw.Length; $i++) {
        if ($parser.State -eq "normal") {
            $i = Step-NormalExtraChar -Raw $Raw -Index $i -Parser $parser
        } elseif ($parser.State -eq "single") {
            if ($Raw[$i] -eq "'") { $parser.State = "normal" } else { [void]$parser.Token.Append($Raw[$i]) }
        } else {
            $i = Step-DoubleExtraChar -Raw $Raw -Index $i -Parser $parser
        }
    }
    if ($parser.State -ne "normal") { Fail-Action "Unterminated quote in extra-args" }
    if ($parser.HasToken) { [void]$parser.Result.Add($parser.Token.ToString()) }
    return ,($parser.Result.ToArray())
}

function Split-GateRules {
    param([string]$Raw)
    if ([string]::IsNullOrWhiteSpace($Raw)) { return ,@() }
    return ,@($Raw -split '[,\s]+' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
}

function Test-ExtraArgsHasFlag {
    param(
        [string[]]$ExtraArgs,
        [string]$Flag
    )
    foreach ($arg in @($ExtraArgs)) {
        if ($arg -eq $Flag -or $arg.StartsWith("${Flag}=")) { return $true }
    }
    return $false
}
