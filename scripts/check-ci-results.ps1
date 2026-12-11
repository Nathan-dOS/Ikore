[CmdletBinding()]
param(
    [string]$ResultsJson = $env:CI_JOB_RESULTS
)

$ErrorActionPreference = 'Stop'
try {
    $results = ConvertFrom-Json -InputObject $ResultsJson -AsHashtable -NoEnumerate
}
catch {
    throw "Invalid CI job results JSON: $($_.Exception.Message)"
}

if ($results -isnot [System.Collections.IDictionary] -or $results.Count -eq 0) {
    throw 'At least one CI job result is required.'
}

$failed = foreach ($job in $results.GetEnumerator()) {
    if ($job.Value -is [System.Collections.IDictionary] -and
        $job.Value.result -is [string] -and $job.Value.result -ceq 'success') {
        continue
    }

    $job.Key
}

if ($failed) {
    throw "Required CI jobs did not succeed: $($failed -join ', '). See their job summaries."
}
Write-Output "All $($results.Count) required CI jobs succeeded."
