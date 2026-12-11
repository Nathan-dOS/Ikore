$ErrorActionPreference = 'Stop'
$tier = Join-Path $PSScriptRoot '../test-tier.ps1'

foreach ($index in 1..3) {
    $plan = & powershell.exe -NoProfile -File $tier -Tier full -TestsOnly -ListOnly -Partition "$index/3"
    if ($LASTEXITCODE -ne 0 -or -not ($plan -match "--partition slice:$index/3$")) {
        throw "The full test plan did not select slice $index/3."
    }
    $runsDoctests = [bool]($plan -match 'cargo test --locked --workspace --doc$')
    if ($runsDoctests -ne ($index -eq 1)) {
        throw "Expected workspace doctests exactly once, on the first slice. Slice $index/3 did not match."
    }
}

$full = & powershell.exe -NoProfile -File $tier -Tier full -TestsOnly -ListOnly
if ($LASTEXITCODE -ne 0 -or $full -match '--partition' -or
    -not ($full -match 'cargo test --locked --workspace --doc$')) {
    throw 'An unpartitioned full run must include the entire workspace and its doctests.'
}
Write-Output 'Test tier selected all three slices and scheduled doctests once.'
