[CmdletBinding()]
param(
    [string]$ResultsJson = $env:CI_JOB_RESULTS
)

$ErrorActionPreference = 'Stop'
$expected = [string[]]@('windows-quality', 'windows-tests', 'windows-release', 'sky', 'linux', 'advisories', 'supply-chain')
$remaining = [System.Collections.Generic.HashSet[string]]::new($expected, [StringComparer]::Ordinal)

# Enumerate JSON properties directly so a duplicate cannot overwrite a failure.
try {
    $document = [System.Text.Json.JsonDocument]::Parse($ResultsJson)
}
catch {
    throw "Invalid CI job results JSON: $($_.Exception.Message)"
}

try {
    $root = $document.RootElement
    if ($root.ValueKind -ne 'Object' -or -not $root.EnumerateObject().MoveNext()) {
        throw 'At least one CI job result is required.'
    }

    $failed = [System.Collections.Generic.List[string]]::new()
    foreach ($job in $root.EnumerateObject()) {
        if (-not $remaining.Remove($job.Name)) {
            $failed.Add("unexpected or duplicate job '$($job.Name)'")
            continue
        }
        if ($job.Value.ValueKind -eq 'Object') {
            $results = @($job.Value.EnumerateObject() | Where-Object { $_.NameEquals('result') })
            if ($results.Count -eq 1 -and $results[0].Value.ValueKind -eq 'String' -and
                $results[0].Value.ValueEquals('success')) {
                continue
            }
        }
        $failed.Add($job.Name)
    }
    foreach ($name in $remaining) { $failed.Add("missing job '$name'") }
    if ($failed.Count) {
        throw "Required CI jobs did not succeed: $($failed -join ', '). See their job summaries."
    }
    Write-Output "All $($expected.Count) required CI jobs succeeded."
}
finally {
    $document.Dispose()
}
