[CmdletBinding()]
param(
    [string]$ContractsDir = '',
    [string[]]$ExemptIds = @()
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$utf8 = [Text.UTF8Encoding]::new($false)

function Invoke-ProcessCaptured {
    param(
        [string]$FileName,
        [string]$Arguments,
        [string]$WorkingDirectory
    )
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $FileName
    $psi.Arguments = $Arguments
    $psi.WorkingDirectory = $WorkingDirectory
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true

    $proc = [System.Diagnostics.Process]::Start($psi)
    $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
    $stderrTask = $proc.StandardError.ReadToEndAsync()
    $proc.WaitForExit()
    [PSCustomObject]@{
        ExitCode = $proc.ExitCode
        StdOut   = $stdoutTask.Result
        StdErr   = $stderrTask.Result
    }
}

$validSlicePattern = '^(4\.0|4[a-i])$'
$validIdPattern = '^((OF|CO|SS|ST|HE|BS)-R[0-9]{2}|E([1-9]|1[0-2]))$'

# 1. Discover every #[ignore = "sky-red:<slice>:<id>"] test in ikore-sky and ikore-core.
$scanRoots = @(
    (Join-Path $repoRoot 'crates\ikore-sky'),
    (Join-Path $repoRoot 'crates\ikore-core')
)
$discovered = New-Object System.Collections.Generic.List[object]

foreach ($scanRoot in $scanRoots) {
    if (-not (Test-Path -LiteralPath $scanRoot)) { continue }
    $rsFiles = Get-ChildItem -LiteralPath $scanRoot -Recurse -Filter '*.rs' | Sort-Object FullName
    foreach ($file in $rsFiles) {
        $rel = $file.FullName.Substring($repoRoot.Length + 1).Replace('\', '/')
        $lines = [IO.File]::ReadAllLines($file.FullName)
        for ($i = 0; $i -lt $lines.Length; $i++) {
            if ($lines[$i] -match '^\s*#\[ignore\s*=\s*"sky-red:([^"]+)"\]') {
                $payload = $Matches[1]
                $parts = $payload.Split(':')
                if ($parts.Length -ne 2) {
                    throw "Invalid sky-red marker at ${rel}:$($i + 1): '$payload' (expected sky-red:<slice>:<id>)"
                }
                $slice = $parts[0]
                $reqId = $parts[1]
                if ($slice -notmatch $validSlicePattern) {
                    throw "Invalid slice '$slice' at ${rel}:$($i + 1)"
                }
                if ($reqId -notmatch $validIdPattern) {
                    throw "Invalid requirement ID '$reqId' at ${rel}:$($i + 1)"
                }
                $fnName = $null
                for ($j = $i + 1; $j -lt [Math]::Min($i + 15, $lines.Length); $j++) {
                    if ($lines[$j] -match '^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z0-9_]+)\s*\(') {
                        $fnName = $Matches[1]
                        break
                    }
                }
                if (-not $fnName) {
                    throw "Could not find test fn after sky-red marker at ${rel}:$($i + 1)"
                }
                $crateName = if ($rel.StartsWith('crates/ikore-sky/')) { 'ikore-sky' } else { 'ikore-core' }
                $discovered.Add([PSCustomObject]@{
                    file  = $rel
                    crate = $crateName
                    fn    = $fnName
                    slice = $slice
                    id    = $reqId
                    line  = $i + 1
                })
            }
        }
    }
}

if ($discovered.Count -eq 0) {
    throw 'No #[ignore = "sky-red:<slice>:<id>"] tests were discovered in crates/ikore-sky or crates/ikore-core.'
}

# Ensure every discovered test matches the `sky_red` filter so none are skipped and
# unrelated #[ignore] benchmark tests in ikore-core are never triggered.
$unmatchedFilter = @($discovered | Where-Object { $_.fn -notmatch 'sky_red' -and $_.file -notmatch 'sky_red' })
if ($unmatchedFilter.Count -gt 0) {
    $names = ($unmatchedFilter | ForEach-Object { "$($_.file):$($_.fn)" }) -join ', '
    throw "Every sky-red test must match the 'sky_red' filter (in fn name or module): $names"
}

# 2. Execute all sky-red ignored tests across ikore-sky and ikore-core (--no-fail-fast
# ensures every test binary runs even though every sky-red test is expected to fail).
$cargoArgs = 'test --no-fail-fast --locked -p ikore-sky -p ikore-core sky_red -- --ignored --test-threads=2'
Write-Output "Running: cargo $cargoArgs"
$run = Invoke-ProcessCaptured -FileName 'cargo' -Arguments $cargoArgs -WorkingDirectory $repoRoot

if ($run.StdErr -match 'error\[E\d+\]' -or $run.StdErr -match 'could not compile') {
    Write-Output $run.StdErr
    throw 'Compilation failed while running sky-red tests.'
}

# 3. Parse test outcomes and per-test failure stdout blocks.
$executedStatus = @{}
$failureBlocks = @{}

$stdoutLines = $run.StdOut -split "`r?`n"
foreach ($line in $stdoutLines) {
    if ($line -match '^test\s+(\S+)\s+\.\.\.\s+(ok|FAILED|ignored)\s*$') {
        $fullName = $Matches[1]
        $status = $Matches[2]
        if ($status -ne 'ignored') {
            $executedStatus[$fullName] = $status
        }
    }
}

$currentBlockTest = $null
$currentBuffer = New-Object System.Collections.Generic.List[string]
foreach ($line in $stdoutLines) {
    if ($line -match '^----\s+(\S+)\s+stdout\s+----\s*$') {
        if ($currentBlockTest) {
            $failureBlocks[$currentBlockTest] = ($currentBuffer -join "`n")
        }
        $currentBlockTest = $Matches[1]
        $currentBuffer = New-Object System.Collections.Generic.List[string]
        continue
    }
    if ($line -match '^failures:\s*$' -or $line -match '^test result:') {
        if ($currentBlockTest) {
            $failureBlocks[$currentBlockTest] = ($currentBuffer -join "`n")
            $currentBlockTest = $null
        }
        continue
    }
    if ($currentBlockTest) {
        $currentBuffer.Add($line)
    }
}
if ($currentBlockTest) {
    $failureBlocks[$currentBlockTest] = ($currentBuffer -join "`n")
}

# 4. Validate every discovered sky-red test.
$reportTests = New-Object System.Collections.Generic.List[object]
$passedEmpty = 0
$wrongReason = 0
$missingExecuted = 0

foreach ($item in $discovered) {
    $matchesExecuted = @($executedStatus.Keys | Where-Object { $_ -eq $item.fn -or $_.EndsWith("::$($item.fn)") })
    if ($matchesExecuted.Count -eq 0) {
        $missingExecuted++
        $reportTests.Add([PSCustomObject]@{
            file         = $item.file
            crate        = $item.crate
            test         = $item.fn
            slice        = $item.slice
            id           = $item.id
            outcome      = 'missing'
            reasonKind   = 'not_executed'
            reasonDetail = 'Test was discovered in source but did not execute under cargo test.'
        })
        continue
    }
    if ($matchesExecuted.Count -gt 1) {
        $wrongReason++
        $reportTests.Add([PSCustomObject]@{
            file         = $item.file
            crate        = $item.crate
            test         = $item.fn
            slice        = $item.slice
            id           = $item.id
            outcome      = 'ambiguous'
            reasonKind   = 'duplicate_test_name'
            reasonDetail = "Matched multiple executed tests: $($matchesExecuted -join ', ')"
        })
        continue
    }

    $execKey = $matchesExecuted[0]
    $status = $executedStatus[$execKey]
    if ($status -eq 'ok') {
        $passedEmpty++
        $reportTests.Add([PSCustomObject]@{
            file         = $item.file
            crate        = $item.crate
            test         = $execKey
            slice        = $item.slice
            id           = $item.id
            outcome      = 'passed'
            reasonKind   = 'empty_or_unexpected_pass'
            reasonDetail = 'A sky-red test passed unexpectedly.'
        })
        continue
    }

    $block = if ($failureBlocks.ContainsKey($execKey)) { $failureBlocks[$execKey] } else { '' }
    $expectedTodo = "not yet implemented: sky:$($item.slice)"
    $isExpectedTodo = $block.Contains($expectedTodo)
    $expectedAssertTag = "assertion failed (sky:$($item.slice)):"
    $isBehavioralAssert = (
        $item.crate -eq 'ikore-core' -and
        ($block.Contains($expectedAssertTag) -or ($block -match 'assertion (`?left [!=]= right`? )?failed')) -and
        ($block -notmatch 'called `Result::unwrap\(\)`|called `Option::unwrap\(\)`|No such file|The system cannot find')
    )

    if ($isExpectedTodo) {
        $reportTests.Add([PSCustomObject]@{
            file         = $item.file
            crate        = $item.crate
            test         = $execKey
            slice        = $item.slice
            id           = $item.id
            outcome      = 'red_ok'
            reasonKind   = 'todo_slice_match'
            reasonDetail = $expectedTodo
        })
    } elseif ($isBehavioralAssert) {
        $firstLine = ($block -split "`r?`n" | Where-Object { $_.Trim() -ne '' } | Select-Object -First 2) -join ' | '
        $reportTests.Add([PSCustomObject]@{
            file         = $item.file
            crate        = $item.crate
            test         = $execKey
            slice        = $item.slice
            id           = $item.id
            outcome      = 'red_ok'
            reasonKind   = 'existing_code_assertion'
            reasonDetail = $firstLine
        })
    } else {
        $wrongReason++
        $firstLine = ($block -split "`r?`n" | Where-Object { $_.Trim() -ne '' } | Select-Object -First 3) -join ' | '
        $reportTests.Add([PSCustomObject]@{
            file         = $item.file
            crate        = $item.crate
            test         = $execKey
            slice        = $item.slice
            id           = $item.id
            outcome      = 'wrong_reason'
            reasonKind   = 'unexpected_panic'
            reasonDetail = $firstLine
        })
    }
}

# Check for any executed test that was NOT in discovered (guard against stray tests).
$discoveredFns = @{}
foreach ($item in $discovered) { $discoveredFns[$item.fn] = $true }
$extraExecuted = @($executedStatus.Keys | Where-Object {
    $short = ($_ -split '::')[-1]
    -not $discoveredFns.ContainsKey($short)
})

# 5. Aggregate counts by slice and by requirement ID.
$countsBySlice = [ordered]@{}
foreach ($grp in ($discovered | Group-Object slice | Sort-Object Name)) {
    $countsBySlice[$grp.Name] = $grp.Count
}
$countsById = [ordered]@{}
foreach ($grp in ($discovered | Group-Object id | Sort-Object Name)) {
    $countsById[$grp.Name] = $grp.Count
}

# 6. Optional contract ID completeness verification.
$contractCoverage = $null
$missingContractIds = @()
if ($ContractsDir -and (Test-Path -LiteralPath $ContractsDir)) {
    $contractIds = New-Object System.Collections.Generic.HashSet[string]
    $specFiles = @(
        'Observatory-Format-Specification.md',
        'Coordinates-Specification.md',
        'Sky-Search-Specification.md',
        'Sky-Search-Tool-Specification.md',
        'Observatory-Human-Edits-Specification.md',
        'Branch-Switching-Specification.md'
    )
    foreach ($spec in $specFiles) {
        $specPath = Join-Path $ContractsDir $spec
        if (-not (Test-Path -LiteralPath $specPath)) {
            throw "Expected contract specification not found: $specPath"
        }
        foreach ($line in [IO.File]::ReadAllLines($specPath)) {
            if ($line -match '^###\s+((?:OF|CO|SS|ST|HE|BS)-R[0-9]{2})\b') {
                [void]$contractIds.Add($Matches[1])
            }
        }
    }
    foreach ($n in 1..12) {
        [void]$contractIds.Add("E$n")
    }
    $exemptSet = New-Object System.Collections.Generic.HashSet[string]
    foreach ($e in $ExemptIds) { [void]$exemptSet.Add($e) }
    $missingContractIds = @(
        $contractIds | Where-Object {
            (-not $countsById.Contains($_)) -and (-not $exemptSet.Contains($_))
        } | Sort-Object
    )
    $contractCoverage = [PSCustomObject]@{
        totalContractAndScaleIds = $contractIds.Count
        coveredByTests           = @($contractIds | Where-Object { $countsById.Contains($_) }).Count
        exempted                 = @($contractIds | Where-Object { (-not $countsById.Contains($_)) -and $exemptSet.Contains($_) }).Count
        missing                  = $missingContractIds
    }
}

$ok = (
    $passedEmpty -eq 0 -and
    $wrongReason -eq 0 -and
    $missingExecuted -eq 0 -and
    $extraExecuted.Count -eq 0 -and
    $missingContractIds.Count -eq 0
)

$report = [PSCustomObject]@{
    generatedAt          = [datetime]::UtcNow.ToString('o')
    ok                   = $ok
    totalTests           = $discovered.Count
    redOkCount           = @($reportTests | Where-Object { $_.outcome -eq 'red_ok' }).Count
    passedEmptyCount     = $passedEmpty
    wrongReasonCount     = $wrongReason
    missingExecutedCount = $missingExecuted
    extraExecutedTests   = $extraExecuted
    countsBySlice        = $countsBySlice
    countsById           = $countsById
    contractCoverage     = $contractCoverage
    tests                = $reportTests
}

$outDir = Join-Path $repoRoot 'target\sky-red'
[IO.Directory]::CreateDirectory($outDir) | Out-Null
$outFile = Join-Path $outDir 'report.json'
[IO.File]::WriteAllText($outFile, ($report | ConvertTo-Json -Depth 6), $utf8)

Write-Output "sky-red report written to $outFile"
Write-Output ("Summary: total={0}, red_ok={1}, passed_empty={2}, wrong_reason={3}, missing={4}, extra={5}" -f `
    $report.totalTests, $report.redOkCount, $passedEmpty, $wrongReason, $missingExecuted, $extraExecuted.Count)

if (-not $ok) {
    foreach ($bad in ($reportTests | Where-Object { $_.outcome -ne 'red_ok' })) {
        Write-Output "FAIL [$($bad.outcome)] $($bad.test) ($($bad.slice):$($bad.id)): $($bad.reasonDetail)"
    }
    if ($extraExecuted.Count -gt 0) {
        Write-Output "FAIL [extra_executed]: $($extraExecuted -join ', ')"
    }
    if ($missingContractIds.Count -gt 0) {
        Write-Output "FAIL [uncovered_contract_ids]: $($missingContractIds -join ', ')"
    }
    exit 1
}

Write-Output 'sky-red verification passed: every test failed for the expected reason and none passed.'
exit 0
