[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$gate = Join-Path $PSScriptRoot '../check-ci-results.ps1'
$expected = @('windows-quality', 'windows-tests', 'windows-release', 'sky', 'linux', 'advisories', 'supply-chain')

# Check the workflow separately: GitHub passes a single result for the entire matrix.
$workflow = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../../.github/workflows/ci.yml')
function Get-JobBlock([string]$name) {
    $match = [regex]::Match($workflow, "(?ms)^  ${name}:\r?\n(.*?)(?=^  [\w-]+:|\z)")
    if (-not $match.Success) { throw "Missing workflow job: $name" }
    return $match.Groups[1].Value
}

$required = Get-JobBlock 'required'
if ($required -cnotmatch '(?m)^    needs: \[([^\]]+)\]\s*$') { throw 'Missing CI Required dependency list.' }
$needs = $Matches[1] -split ',\s*'
if (Compare-Object $expected $needs -CaseSensitive) { throw 'Unexpected CI Required dependency list.' }
if ($required -cnotmatch '(?m)^          CI_JOB_RESULTS: \$\{\{ toJSON\(needs\) \}\}\s*$' -or
    $required -cnotmatch '(?m)^        run: \./scripts/check-ci-results\.ps1\s*$') {
    throw 'CI Required must validate the complete needs map.'
}
$windows = Get-JobBlock 'windows-tests'
$slice = 'run: ./scripts/test-tier.ps1 -Tier full -TestsOnly -Partition ''${{ matrix.shard }}/${{ strategy.job-total }}'''
if ($windows -cnotmatch '(?m)^      matrix:\s*\n        shard: \[1,\s*2,\s*3\]\s*$' -or
    $windows -cmatch '(?m)^        (include|exclude):' -or
    ($windows -split '\r?\n').Trim() -cnotcontains $slice) {
    throw 'Windows tests must run all three full workspace slices.'
}

function New-SuccessMap {
    $jobs = [ordered]@{}
    foreach ($id in $expected) { $jobs[$id] = @{ result = 'success'; outputs = @{} } }
    return $jobs
}

$errors = [System.Collections.Generic.List[string]]::new()
$rejections = [System.Collections.Generic.List[object]]::new()
function Add-Rejection([string]$name, $jobs, [string]$reason) {
    $json = if ($jobs -is [string]) { $jobs } else { ConvertTo-Json -InputObject $jobs -Depth 5 -Compress }
    $rejections.Add(@{ name = $name; json = $json; expected = $reason })
}

$success = ConvertTo-Json -InputObject (New-SuccessMap) -Depth 5 -Compress
$previous = $env:CI_JOB_RESULTS
try {
    $env:CI_JOB_RESULTS = $success
    & $gate
} finally {
    $env:CI_JOB_RESULTS = $previous
}

foreach ($id in $expected) {
    foreach ($outcome in 'failure', 'cancelled', 'skipped', 'neutral') {
        $jobs = New-SuccessMap
        $jobs[$id].result = $outcome
        Add-Rejection "$id $outcome" $jobs $id
    }
    $jobs = New-SuccessMap
    $jobs[$id] = @{}
    Add-Rejection "$id missing result" $jobs $id
    $jobs.Remove($id)
    Add-Rejection "$id absent" $jobs $id
    $jobs['replacement'] = @{ result = 'success' }
    Add-Rejection "$id renamed" $jobs $id
}

$jobs = New-SuccessMap
foreach ($id in $expected[0..4]) { $jobs[$id].result = 'skipped' }
Add-Rejection 'rejected dependency preflight with successful audits' $jobs 'windows-tests'

$jobs = New-SuccessMap
$jobs['extra'] = @{ result = 'success' }
Add-Rejection 'unexpected job' $jobs 'extra'
Add-Rejection 'wrong job case' ($success.Replace('sky', 'Sky')) 'sky'
Add-Rejection 'duplicate job' ('{"sky":{"result":"failure"},' + $success.Substring(1)) 'sky'
$duplicate = $success.Replace('"sky":{', '"sky":{"result":"failure",')
Add-Rejection 'duplicate outcome' $duplicate 'sky'
foreach ($bad in @(@{ result = @('success') }, @{ result = 'Success' }, @{ Result = 'success' }, $null, 'success')) {
    $jobs = New-SuccessMap
    $jobs['sky'] = $bad
    Add-Rejection 'malformed Sky result' $jobs 'sky'
}
Add-Rejection 'empty map' '{}' 'At least one CI job result'
Add-Rejection 'array instead of map' ('[' + $success + ']') 'At least one CI job result'
Add-Rejection 'invalid JSON' '{"tests":' 'Invalid CI job results JSON'

foreach ($check in $rejections) {
    $failure = $null
    try { $null = & $gate -ResultsJson $check.json }
    catch { $failure = $_.Exception.Message }
    if ($null -eq $failure -or -not $failure.Contains($check.expected)) {
        $errors.Add("Expected '$($check.name)' to be rejected with '$($check.expected)', got '$failure'.")
    }
}
if ($errors.Count) { throw ($errors -join [Environment]::NewLine) }
Write-Output "CI result gate passed its $($rejections.Count + 1) cases."
