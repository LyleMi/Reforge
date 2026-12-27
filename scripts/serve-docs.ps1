[CmdletBinding()]
param(
    [string]$Destination = "target/docs-site"
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot

Push-Location $repoRoot
try {
    & node scripts/serve-pages.mjs $Destination
    if ($LASTEXITCODE -ne 0) {
        throw "documentation server exited with code $LASTEXITCODE"
    }
}
finally {
    Pop-Location
}
