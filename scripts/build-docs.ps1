[CmdletBinding()]
param(
    [string]$Destination = "target/docs-site"
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot

Push-Location $repoRoot
try {
    & node scripts/build-pages.mjs $Destination
    if ($LASTEXITCODE -ne 0) {
        throw "failed to build documentation site"
    }
}
finally {
    Pop-Location
}
