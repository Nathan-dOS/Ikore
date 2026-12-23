# The latency rule of the ADR-039 benchmark, as Nathan set it on 2026-12-23 (F28-C4-4A-1):
# P99 at most 16.67 ms, and P95 at most 4 ms above the idle app measured in the same session.
# There is no fixed P95 limit: on a 120 Hz screen the idle app alone sits above 8.33 ms.

$LatencyP99LimitMs = 16.67
$LatencyP95AboveIdleMs = 4.0

function Get-LatencyVerdict {
    param(
        [Parameter(Mandatory)][double]$P95Ms,
        [Parameter(Mandatory)][double]$P99Ms,
        # Left out only for the idle run itself, which has nothing to be compared with.
        [Nullable[double]]$IdleP95Ms = $null
    )
    $failures = [System.Collections.Generic.List[string]]::new()
    if ($P99Ms -gt $LatencyP99LimitMs) {
        $failures.Add("P99 of $P99Ms ms is above $LatencyP99LimitMs ms")
    }
    if ($null -ne $IdleP95Ms -and $P95Ms -gt ($IdleP95Ms + $LatencyP95AboveIdleMs)) {
        $failures.Add("P95 of $P95Ms ms is more than $LatencyP95AboveIdleMs ms above the idle $IdleP95Ms ms")
    }
    [pscustomobject]@{
        passed = $failures.Count -eq 0
        failures = @($failures)
    }
}
