# Renders the views of a views JSON with the viewer and compares them with a folder of
# original-client captures. Writes <RunsDir>\<timestamp>\ with per-view images,
# report.json and summary.md. -Save reads the lot from a save (.sims3 folder or its .nhd)
# instead of the installed world; the save is only read. See docs/original-client.md.
param(
    [Parameter(Mandatory)][string]$Originals,
    [string]$Views = (Join-Path $PSScriptRoot 'monotone-noon.views.json'),
    [string]$RunsDir = (Join-Path (Split-Path $Originals -Parent) 'runs'),
    [string]$Save
)
$ErrorActionPreference = 'Stop'
if (-not $env:OPENHOOD_GAME_DIR) { throw 'Set OPENHOOD_GAME_DIR to the local installation.' }
$run = Join-Path $RunsDir (Get-Date -Format 'yyyyMMdd-HHmmss')
$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Push-Location $repo
try {
    $arguments = @('--views', $Views, '--originals', $Originals, '--out', $run)
    if ($Save) { $arguments += @('--save', $Save) }
    cargo run --release -q -p oh-tools --bin lot-compare -- @arguments
    if ($LASTEXITCODE -ne 0) { throw "lot-compare failed with exit code $LASTEXITCODE" }
} finally {
    Pop-Location
}
Get-Content -Encoding UTF8 (Join-Path $run 'summary.md')
