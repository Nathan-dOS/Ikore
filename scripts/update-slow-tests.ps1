[CmdletBinding()]
param(
    # JUnit report of a complete run: `cargo nt` (default profile) writes it here.
    [string]$JUnit = 'target\nextest\default\junit.xml',
    # Tests at or above this many seconds leave the `fast` profile.
    [double]$ThresholdSeconds = 5,
    # Show the list without rewriting .config/nextest.toml.
    [switch]$DryRun
)

# Regenerates the slow-test exclusion of the nextest `fast` profile
# (.config/nextest.toml, between the BEGIN/END markers) from a measured run.
# Run it after a complete `cargo nt` on an otherwise idle machine; commit the
# result. The large integration tests (package ikore-test-support, kind test)
# are always excluded from `fast` and are not listed one by one.

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$configPath = Join-Path $repoRoot '.config\nextest.toml'
$junitPath = if ([IO.Path]::IsPathRooted($JUnit)) { $JUnit } else { Join-Path $repoRoot $JUnit }
if (-not (Test-Path -LiteralPath $junitPath)) {
    throw "JUnit report not found: $junitPath. Run a complete 'cargo nt' first."
}

[xml]$report = [IO.File]::ReadAllText($junitPath)
$slow = New-Object System.Collections.Generic.List[object]
foreach ($suite in $report.testsuites.testsuite) {
    $binary = [string]$suite.name
    if ($binary -like 'ikore-test-support::*') { continue }
    foreach ($case in @($suite.testcase)) {
        $seconds = [double]::Parse([string]$case.time, [Globalization.CultureInfo]::InvariantCulture)
        if ($seconds -ge $ThresholdSeconds) {
            $slow.Add([pscustomobject]@{ Binary = $binary; Test = [string]$case.name; Seconds = $seconds })
        }
    }
}
$sorted = @($slow | Sort-Object Binary, Test)

$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("# BEGIN generated slow tests (scripts/update-slow-tests.ps1, threshold $ThresholdSeconds s, $($sorted.Count) tests)")
$lines.Add("default-filter = '''")
$lines.Add('not (package(ikore-test-support) & kind(test))')
if ($sorted.Count -gt 0) {
    $lines.Add('and not (')
    for ($i = 0; $i -lt $sorted.Count; $i++) {
        $prefix = if ($i -eq 0) { '    ' } else { '  | ' }
        $lines.Add("$prefix(binary_id($($sorted[$i].Binary)) & test(=$($sorted[$i].Test)))")
    }
    $lines.Add(')')
}
$lines.Add("'''")
$lines.Add('# END generated slow tests')

if ($DryRun) {
    $sorted | Sort-Object Seconds -Descending | Format-Table Seconds, Binary, Test -AutoSize | Out-String -Width 300 | Write-Output
    $lines | Write-Output
    exit 0
}

$config = [IO.File]::ReadAllText($configPath)
$pattern = '(?ms)^# BEGIN generated slow tests.*?^# END generated slow tests\r?$'
if ($config -notmatch $pattern) { throw "Markers not found in $configPath." }
$updated = [regex]::Replace($config, $pattern, ($lines -join "`n"))
[IO.File]::WriteAllText($configPath, $updated, [Text.UTF8Encoding]::new($false))
Write-Output "Updated $configPath with $($sorted.Count) slow test(s) at or above $ThresholdSeconds s."
