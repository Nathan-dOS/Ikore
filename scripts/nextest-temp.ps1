# nextest setup script (.config/nextest.toml): gives a direct `cargo nextest run`
# its own temporary folder and removes it when the run ends (docs/testing.md,
# "Temporary files"). Windows only.
#
# Nextest has no teardown hook, so the setup step starts this same script again as
# a hidden process that waits for nextest to exit. By then every test process has
# ended, so no open database can keep a folder alive.
param(
    [int]$CleanAfter,
    [string]$Folder
)
$ErrorActionPreference = 'Stop'

# `rd` removes junctions without following them; `\\?\` reaches long paths.
# Only folders under `ikore-tests` are ever removed.
function Remove-TestFolder([string]$path) {
    if ((Split-Path -Leaf (Split-Path -Parent $path)) -ne 'ikore-tests') { return }
    & cmd.exe /d /c "rd /s /q `"\\?\$path`" 2>nul"
}

if ($CleanAfter) {
    Wait-Process -Id $CleanAfter -ErrorAction SilentlyContinue
    # A process started by a test may take a moment to exit.
    foreach ($attempt in 1..20) {
        Remove-TestFolder $Folder
        if (-not [IO.Directory]::Exists($Folder)) { break }
        Start-Sleep -Seconds 3
    }
    exit 0
}

if (-not $env:NEXTEST_ENV) { throw 'NEXTEST_ENV is not set: this script runs from cargo nextest.' }

# test-tier.ps1 and gate-stage7.ps1 already isolate their runs.
if ([IO.Path]::GetTempPath() -like '*\ikore-tests\*') { exit 0 }

. (Join-Path $PSScriptRoot 'test-temp.ps1')

# Folders of a run whose cleanup never happened (a shutdown, a killed window).
$root = Join-Path ([IO.Path]::GetTempPath()) 'ikore-tests'
if ([IO.Directory]::Exists($root)) {
    Get-ChildItem -LiteralPath $root -Directory |
        Where-Object { $_.CreationTimeUtc -lt [datetime]::UtcNow.AddDays(-2) } |
        ForEach-Object { Remove-TestFolder $_.FullName }
}

$state = Start-IkoreTestTemp
if ($null -eq $state) { exit 0 }

$parent = (Get-CimInstance Win32_Process -Filter "ProcessId=$PID").ParentProcessId
$parentName = (Get-Process -Id $parent -ErrorAction SilentlyContinue).ProcessName
if ($env:IKORE_KEEP_TEST_TEMP -eq '1') {
    Write-Output "Test temporary folder kept: $($state.Path)"
}
elseif ($parentName -like 'cargo*') {
    Start-Process -FilePath 'powershell.exe' -WindowStyle Hidden -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"",
        '-CleanAfter', $parent, '-Folder', "`"$($state.Path)`"")
}
else {
    Write-Warning "Unexpected parent process '$parentName': '$($state.Path)' stays until a later run."
}

$lines = "TEMP=$($state.Path)`nTMP=$($state.Path)`n"
[IO.File]::AppendAllText($env:NEXTEST_ENV, $lines, (New-Object Text.UTF8Encoding($false)))
