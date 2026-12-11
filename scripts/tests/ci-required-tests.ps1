[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$gate = Join-Path $PSScriptRoot '../check-ci-results.ps1'

$success = '{"windows-tests":{"result":"success"},"advisories":{"result":"success"}}'
& $gate -ResultsJson $success

$rejections = @(
    @{ name = 'failed job'; json = '{"tests":{"result":"failure"}}'; expected = 'tests' }
    @{ name = 'cancelled job'; json = '{"tests":{"result":"cancelled"}}'; expected = 'tests' }
    @{ name = 'skipped job'; json = '{"tests":{"result":"skipped"}}'; expected = 'tests' }
    @{ name = 'neutral job'; json = '{"tests":{"result":"neutral"}}'; expected = 'tests' }
    @{ name = 'missing outcome'; json = '{"tests":{}}'; expected = 'tests' }
    @{ name = 'malformed outcome'; json = '{"tests":{"result":["success"]}}'; expected = 'tests' }
    @{ name = 'mixed results'; json = '{"tests":{"result":"success"},"audit":{"result":"failure"}}'; expected = 'audit' }
    @{
        name = 'rejected dependency preflight with successful audits'
        expected = 'windows-tests'
        json = '{
            "windows-quality":{"result":"skipped"},
            "windows-tests":{"result":"skipped"},
            "windows-release":{"result":"skipped"},
            "sky":{"result":"skipped"},
            "linux":{"result":"skipped"},
            "advisories":{"result":"success"},
            "supply-chain":{"result":"success"}
        }'
    }
    @{ name = 'missing job map'; json = '{}'; expected = 'At least one CI job result' }
    @{ name = 'array instead of map'; json = '[{"tests":{"result":"success"}}]'; expected = 'At least one CI job result' }
    @{ name = 'invalid JSON'; json = '{"tests":'; expected = 'Invalid CI job results JSON' }
)

foreach ($check in $rejections) {
    $failure = $null
    try {
        & $gate -ResultsJson $check.json
    }
    catch {
        $failure = $_.Exception.Message
    }

    if ($null -eq $failure -or -not $failure.Contains($check.expected)) {
        throw "Expected '$($check.name)' to be rejected with '$($check.expected)', got '$failure'."
    }
}

Write-Output "CI result gate passed its $($rejections.Count + 1) cases."
