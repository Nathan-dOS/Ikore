<#
.SYNOPSIS
    Opens Ikore on offline demonstration data, for a person to look at.

.DESCRIPTION
    Requires a binary compiled with the `visual-qa` feature:
    `cargo build --release -p ikore-app --features visual-qa`.

    Every run gets a new data folder under target\visual-demo, so the database of the
    installed app is never read. The demonstration puts the core aside: no agent runs,
    no model is called and nothing the developer does is written.

    -Workspace opens a real folder with the real core instead, still in a new data folder.

    -Scenario demo-4g offers the profiles in Settings. What is applied there is saved in the
    data folder of the run: -Again opens the last one, as the next start of the app would.

.EXAMPLE
    .\scripts\open-visual-demo.ps1 -Theme light
.EXAMPLE
    .\scripts\open-visual-demo.ps1 -Scenario 4b-edit-approve
.EXAMPLE
    .\scripts\open-visual-demo.ps1 -Scenario demo-4d4 -Look compact
.EXAMPLE
    .\scripts\open-visual-demo.ps1 -Scenario demo-4g -FailSave
.EXAMPLE
    .\scripts\open-visual-demo.ps1 -Scenario demo-4g -Again
#>
[CmdletBinding()]
param(
    [string]$Scenario = 'demo-4b',
    [ValidateSet('dark', 'light')]
    [string]$Theme = 'dark',
    [ValidatePattern('^\d+x\d+$')]
    [string]$WindowSize = '1440x900',
    [switch]$ReducedMotion,
    # A profile, before the profiles can be chosen in Settings (4G).
    [Alias('Fonts')]
    [ValidateSet('', 'ikore-default', 'industrial', 'modern', 'compact', 'comfortable', 'high-contrast')]
    [string]$Look = '',
    # Makes the first save of a profile fail, to see what the app says.
    [switch]$FailSave,
    # Opens the data folder of the last `demo-4g` again.
    [switch]$Again,
    [string]$Workspace = '',
    [string]$BinaryPath = ''
)

$ErrorActionPreference = 'Stop'
$repositoryRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($BinaryPath)) {
    $BinaryPath = Join-Path $repositoryRoot 'target\release\ikore.exe'
}
if (-not (Test-Path -LiteralPath $BinaryPath -PathType Leaf)) {
    throw "Build it first: cargo build --release -p ikore-app --features visual-qa (missing $BinaryPath)"
}

$offersProfiles = $Scenario -eq 'demo-4g' -or ($Scenario -like '4g-*' -and $Scenario -ne '4g-fonts')
$lastFile = Join-Path $repositoryRoot 'target\visual-demo\last-profiles.txt'
if ($Again) {
    if ($Scenario -ne 'demo-4g') { throw '-Again is for -Scenario demo-4g.' }
    if (-not (Test-Path -LiteralPath $lastFile)) { throw 'Open -Scenario demo-4g once first.' }
    $dataDir = (Get-Content -LiteralPath $lastFile -Raw).Trim()
    if (-not (Test-Path -LiteralPath $dataDir -PathType Container)) { throw "The folder $dataDir is gone." }
} else {
    $dataDir = Join-Path $repositoryRoot ('target\visual-demo\' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $dataDir -Force | Out-Null
    if ($Scenario -eq 'demo-4g') { Set-Content -LiteralPath $lastFile -Value $dataDir -Encoding utf8 }
}

$env:IKORE_DATA_DIR = $dataDir
$env:HVC_DATA_DIR = $dataDir
# With the profiles, the saved choice says which mode it is, unless one is asked for.
$env:IKORE_VISUAL_QA_THEME = if ($offersProfiles -and -not $PSBoundParameters.ContainsKey('Theme')) { '' } else { $Theme }
$env:IKORE_VISUAL_QA_REDUCED_MOTION = if ($ReducedMotion) { '1' } else { '0' }
$env:IKORE_VISUAL_QA_WINDOW_SIZE = $WindowSize
$env:IKORE_VISUAL_QA_PROFILE = $Look
Remove-Item Env:IKORE_VISUAL_QA_READY_FILE, Env:IKORE_VISUAL_QA_EXIT_AFTER_MS -ErrorAction SilentlyContinue
$env:IKORE_VISUAL_QA_OFFER_PROFILES = if ($offersProfiles) { '1' } else { '' }
$env:IKORE_VISUAL_QA_FAIL_SAVES = if ($FailSave) { '1' } else { '' }
if ([string]::IsNullOrWhiteSpace($Workspace)) {
    $env:IKORE_VISUAL_QA_SCENARIO = $Scenario
} else {
    # The screen the folder opens on: Pipelines, or the one of a `*-project` scenario.
    $env:IKORE_VISUAL_QA_SCENARIO = if ($Scenario -like '*-project') { $Scenario } else { '4b-project' }
    $env:IKORE_VISUAL_QA_WORKSPACE = (Resolve-Path -LiteralPath $Workspace).Path
}

Start-Process -FilePath $BinaryPath
Write-Host "Ikore opened with its own data in $dataDir"
