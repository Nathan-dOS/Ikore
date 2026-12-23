[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\lib\latency-verdict.ps1')

$cases = @(
    @{ name = 'idle itself above the old fixed P95'; p95 = 9.01; p99 = 10.48; idle = $null; passed = $true }
    @{ name = 'idle with dropped frames'; p95 = 9.01; p99 = 18.06; idle = $null; passed = $false }
    @{ name = 'screen close to idle'; p95 = 12.63; p99 = 14.43; idle = 9.01; passed = $true }
    @{ name = 'exactly 4 ms above idle'; p95 = 13.01; p99 = 16.67; idle = 9.01; passed = $true }
    @{ name = 'too far above idle'; p95 = 13.02; p99 = 14.0; idle = 9.01; passed = $false }
    @{ name = 'P99 over the frame budget'; p95 = 9.0; p99 = 16.68; idle = 9.01; passed = $false }
)

foreach ($case in $cases) {
    $verdict = Get-LatencyVerdict -P95Ms $case.p95 -P99Ms $case.p99 -IdleP95Ms $case.idle
    if ($verdict.passed -ne $case.passed) {
        throw "Expected '$($case.name)' to have passed=$($case.passed): $($verdict.failures -join '; ')"
    }
}

Write-Output "Latency rule passed its $($cases.Count) cases."
