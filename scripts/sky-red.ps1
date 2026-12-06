[CmdletBinding()]
param(
    [string]$ContractsDir = '',
    [string[]]$ExemptIds = @(),
    [string[]]$GreenSlices = @(),
    [string]$FrozenBase = '',
    [string]$TodoBaseline = ''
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

function Invoke-SkyStaticCheck {
    param(
        [string]$RepoRoot
    )

    $forbiddenFields = @(
        'budget_debited',
        'connection_remains_alive',
        'attached_to_process_tree_job',
        'validation_outside_guard',
        'ollama_outside_guard',
        'atomic_rename_inside_guard',
        'created_commit',
        'watchers_resumed',
        'pulsation_paused',
        'user_notified',
        'ran_git_switch',
        'user_alert_emitted',
        'quarantined_event_emitted',
        'interactive_served_first',
        'reemitted_after_crash',
        'counted_human_attempt',
        'scheduled_auto_revert',
        'tombstone_prevailed',
        'isolated_constellation',
        'reverted_in_file',
        'preserved_in_human_notes',
        'preserved_local_only',
        'triggers_path_c_or_disabled',
        'emits_sky_busy',
        'sky_event_rows_written',
        'docs_stale_outbox_rows_written',
        'flushed_rows',
        'dropped_rows'
    )

    $interfaceRoots = @(
        (Join-Path $RepoRoot 'crates\ikore-sky\src'),
        (Join-Path $RepoRoot 'crates\ikore-core\src\sky_host')
    )

    $violations = New-Object System.Collections.Generic.List[string]
    $interfaceFilesScanned = 0

    foreach ($root in $interfaceRoots) {
        if (-not (Test-Path -LiteralPath $root)) {
            throw "Interface directory missing: $root"
        }
        foreach ($file in (Get-ChildItem -LiteralPath $root -Recurse -Filter '*.rs' | Sort-Object FullName)) {
            $interfaceFilesScanned++
            $rel = $file.FullName.Substring($RepoRoot.Length + 1).Replace('\', '/')
            $lines = [IO.File]::ReadAllLines($file.FullName)
            for ($i = 0; $i -lt $lines.Length; $i++) {
                $line = $lines[$i]
                foreach ($field in $forbiddenFields) {
                    if ($line -match "\b$([regex]::Escape($field))\b") {
                        $violations.Add("FORBIDDEN_FIELD ${rel}:$($i + 1): $field")
                    }
                }
                if ($line -match '\binspect_[A-Za-z0-9_]+\s*\(' -or
                    $line -match '\bverify_[A-Za-z0-9_]*terminates[A-Za-z0-9_]*\s*\(' -or
                    $line -match '\bverify_execution_isolation\s*\(') {
                    $violations.Add("FORBIDDEN_FN ${rel}:$($i + 1): $($line.Trim())")
                }
            }
        }
    }

    $testFiles = @()
    $testFiles += Get-ChildItem -LiteralPath (Join-Path $RepoRoot 'crates\ikore-sky\tests') -Filter 'sky_red_*.rs' | Sort-Object FullName
    $coreRed = Join-Path $RepoRoot 'crates\ikore-core\src\sky_red_tests.rs'
    if (Test-Path -LiteralPath $coreRed) {
        $testFiles += Get-Item -LiteralPath $coreRed
    }

    $testFilesScanned = 0
    foreach ($file in $testFiles) {
        $testFilesScanned++
        $rel = $file.FullName.Substring($RepoRoot.Length + 1).Replace('\', '/')
        $lines = [IO.File]::ReadAllLines($file.FullName)
        for ($i = 0; $i -lt $lines.Length; $i++) {
            $line = $lines[$i]
            if ($line -match '\binspect_[A-Za-z0-9_]+\s*\(' -or
                $line -match '\bverify_[A-Za-z0-9_]*terminates[A-Za-z0-9_]*\s*\(' -or
                $line -match '\bverify_execution_isolation\s*\(') {
                $violations.Add("FORBIDDEN_TEST_CALL ${rel}:$($i + 1): $($line.Trim())")
            }
        }
    }

    [PSCustomObject]@{
        InterfaceFilesScanned = $interfaceFilesScanned
        TestFilesScanned      = $testFilesScanned
        Violations            = $violations.ToArray()
    }
}

$allSlices = @('4.0', '4a', '4b', '4c', '4d', '4e', '4f', '4g', '4h', '4i')
$validSlicePattern = '^(4\.0|4[a-i])$'
$validIdPattern = '^((OF|CO|SS|ST|HE|BS)-R[0-9]{2}|E([1-9]|1[0-2]))$'

# Normalize and validate -GreenSlices (handles comma-separated strings under -File).
$normalizedGreenSlices = New-Object System.Collections.Generic.List[string]
$greenSliceSet = New-Object System.Collections.Generic.HashSet[string]
foreach ($rawSlice in @($GreenSlices | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })) {
    if ($rawSlice -notmatch $validSlicePattern) {
        throw "Invalid slice in -GreenSlices: '$rawSlice' (expected 4.0 or 4a..4i)"
    }
    if ($greenSliceSet.Add($rawSlice)) {
        $normalizedGreenSlices.Add($rawSlice)
    }
}
$greenSlicesList = $normalizedGreenSlices.ToArray()

# 0a. Static check (always runs).
$staticResult = Invoke-SkyStaticCheck -RepoRoot $repoRoot
$staticViolations = $staticResult.Violations
Write-Output ("Static check scanned {0} interface files and {1} sky-red test files; violations: {2}" -f `
    $staticResult.InterfaceFilesScanned, $staticResult.TestFilesScanned, $staticViolations.Count)

# 0b. Frozen-test diff check when -FrozenBase is provided.
$resolvedFrozenBase = $null
$frozenDiff = @()
if ($FrozenBase -and $FrozenBase.Trim() -ne '') {
    $frozenBaseArg = $FrozenBase.Trim()
    $verify = Invoke-ProcessCaptured -FileName 'git' -Arguments "rev-parse --verify `"${frozenBaseArg}^{commit}`"" -WorkingDirectory $repoRoot
    if ($verify.ExitCode -ne 0) {
        throw "Invalid -FrozenBase commit '$frozenBaseArg': $($verify.StdErr.Trim())"
    }
    $resolvedFrozenBase = $verify.StdOut.Trim()

    $diffRun = Invoke-ProcessCaptured -FileName 'git' -Arguments "diff --name-only $resolvedFrozenBase -- crates/ikore-sky/tests crates/ikore-core/src/sky_red_tests.rs" -WorkingDirectory $repoRoot
    if ($diffRun.ExitCode -ne 0) {
        throw "git diff failed for -FrozenBase '$resolvedFrozenBase': $($diffRun.StdErr.Trim())"
    }
    $untrackedRun = Invoke-ProcessCaptured -FileName 'git' -Arguments 'ls-files --others --exclude-standard -- crates/ikore-sky/tests crates/ikore-core/src/sky_red_tests.rs' -WorkingDirectory $repoRoot
    if ($untrackedRun.ExitCode -ne 0) {
        throw "git ls-files failed for frozen paths: $($untrackedRun.StdErr.Trim())"
    }

    $frozenSet = New-Object System.Collections.Generic.HashSet[string]
    foreach ($line in (($diffRun.StdOut -split "`r?`n") + ($untrackedRun.StdOut -split "`r?`n"))) {
        $trimmed = $line.Trim()
        if ($trimmed -ne '') {
            [void]$frozenSet.Add($trimmed)
        }
    }
    $frozenList = New-Object System.Collections.Generic.List[string]
    foreach ($x in $frozenSet) {
        $frozenList.Add($x)
    }
    $frozenList.Sort()
    $frozenDiff = $frozenList.ToArray()
}

# 0c. Count todo!("sky:<slice>") across crates/ikore-sky/src and crates/ikore-core/src/sky_host.
$todoBySlice = [ordered]@{}
foreach ($s in $allSlices) {
    $todoBySlice[$s] = 0
}
$todoRoots = @(
    (Join-Path $repoRoot 'crates\ikore-sky\src'),
    (Join-Path $repoRoot 'crates\ikore-core\src\sky_host')
)
$todoRegex = [regex]'todo!\("sky:(4\.0|4[a-i])"\)'
foreach ($todoRoot in $todoRoots) {
    if (-not (Test-Path -LiteralPath $todoRoot)) { continue }
    foreach ($file in (Get-ChildItem -LiteralPath $todoRoot -Recurse -Filter '*.rs' | Sort-Object FullName)) {
        $content = [IO.File]::ReadAllText($file.FullName)
        foreach ($m in $todoRegex.Matches($content)) {
            $sliceKey = $m.Groups[1].Value
            $todoBySlice[$sliceKey] = [int]$todoBySlice[$sliceKey] + 1
        }
    }
}

$resolvedTodoBaseline = $null
$todoBaselineMismatches = @()
if ($TodoBaseline -and $TodoBaseline.Trim() -ne '') {
    $baselinePath = $TodoBaseline.Trim()
    if (-not [IO.Path]::IsPathRooted($baselinePath)) {
        $baselinePath = Join-Path $repoRoot $baselinePath
    }
    if (-not (Test-Path -LiteralPath $baselinePath)) {
        throw "Todo baseline file not found: $baselinePath"
    }
    $resolvedTodoBaseline = (Resolve-Path -LiteralPath $baselinePath).Path
    $baselineJson = [IO.File]::ReadAllText($resolvedTodoBaseline) | ConvertFrom-Json
    if ($null -eq $baselineJson.todoBySlice) {
        throw "Todo baseline file '$resolvedTodoBaseline' is missing 'todoBySlice'."
    }
    $mismatchList = New-Object System.Collections.Generic.List[object]
    foreach ($s in $allSlices) {
        if ($greenSliceSet.Contains($s)) { continue }
        $prop = $baselineJson.todoBySlice.PSObject.Properties[$s]
        if ($null -eq $prop) {
            throw "Todo baseline file '$resolvedTodoBaseline' is missing slice '$s'."
        }
        $expectedCount = [int]$prop.Value
        $actualCount = [int]$todoBySlice[$s]
        if ($actualCount -ne $expectedCount) {
            $mismatchList.Add([PSCustomObject]@{
                slice    = $s
                baseline = $expectedCount
                actual   = $actualCount
            })
        }
    }
    $todoBaselineMismatches = $mismatchList.ToArray()
}

# 1. Discover every sky-red:<slice>:<id> test (ignored attribute or promoted comment marker) in ikore-sky and ikore-core.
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
            if ($lines[$i] -match '^\s*(?:#\[ignore\s*=\s*"sky-red:([^"]+)"\]|//\s*sky-red:([^\s]+)\s*$)') {
                $payload = if ($Matches[1]) { $Matches[1] } else { $Matches[2] }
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
    throw 'No #[ignore = "sky-red:<slice>:<id>"] or // sky-red:<slice>:<id> tests were discovered in crates/ikore-sky or crates/ikore-core.'
}

# Ensure every discovered test matches the `sky_red` filter so none are skipped and
# unrelated #[ignore] benchmark tests in ikore-core are never triggered.
$unmatchedFilter = @($discovered | Where-Object { $_.fn -notmatch 'sky_red' -and $_.file -notmatch 'sky_red' })
if ($unmatchedFilter.Count -gt 0) {
    $names = ($unmatchedFilter | ForEach-Object { "$($_.file):$($_.fn)" }) -join ', '
    throw "Every sky-red test must match the 'sky_red' filter (in fn name or module): $names"
}

# 2. Execute all sky-red tests (promoted and still-ignored) across ikore-sky and ikore-core
# (--no-fail-fast ensures every test binary runs even though non-green sky-red tests are expected
# to fail; the `sky_red` name filter keeps unrelated #[ignore] tests excluded).
$cargoArgs = 'test --no-fail-fast --locked -p ikore-sky -p ikore-core sky_red -- --include-ignored --test-threads=2'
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
$earlyGreen = New-Object System.Collections.Generic.List[string]
$greenFailed = New-Object System.Collections.Generic.List[string]
$greenOkCount = 0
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
    $isGreenSlice = $greenSliceSet.Contains($item.slice)

    if ($isGreenSlice) {
        if ($status -eq 'ok') {
            $greenOkCount++
            $reportTests.Add([PSCustomObject]@{
                file         = $item.file
                crate        = $item.crate
                test         = $execKey
                slice        = $item.slice
                id           = $item.id
                outcome      = 'green_ok'
                reasonKind   = 'green_slice_pass'
                reasonDetail = "Passed in green slice $($item.slice)."
            })
        } else {
            $greenFailed.Add($execKey)
            $block = if ($failureBlocks.ContainsKey($execKey)) { $failureBlocks[$execKey] } else { '' }
            $firstLine = ($block -split "`r?`n" | Where-Object { $_.Trim() -ne '' } | Select-Object -First 3) -join ' | '
            $reportTests.Add([PSCustomObject]@{
                file         = $item.file
                crate        = $item.crate
                test         = $execKey
                slice        = $item.slice
                id           = $item.id
                outcome      = 'green_failed'
                reasonKind   = 'green_slice_failure'
                reasonDetail = $firstLine
            })
        }
        continue
    }

    if ($status -eq 'ok') {
        $earlyGreen.Add($execKey)
        $reportTests.Add([PSCustomObject]@{
            file         = $item.file
            crate        = $item.crate
            test         = $execKey
            slice        = $item.slice
            id           = $item.id
            outcome      = 'early_green'
            reasonKind   = 'unexpected_pass_outside_green_slices'
            reasonDetail = "A sky-red test in non-green slice $($item.slice) passed unexpectedly."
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

$earlyGreenArr = $earlyGreen.ToArray()
$greenFailedArr = $greenFailed.ToArray()
$redOkCount = @($reportTests | Where-Object { $_.outcome -eq 'red_ok' }).Count

$ok = (
    $earlyGreenArr.Count -eq 0 -and
    $greenFailedArr.Count -eq 0 -and
    $wrongReason -eq 0 -and
    $missingExecuted -eq 0 -and
    $extraExecuted.Count -eq 0 -and
    $missingContractIds.Count -eq 0 -and
    $frozenDiff.Count -eq 0 -and
    $todoBaselineMismatches.Count -eq 0 -and
    $staticViolations.Count -eq 0
)

$report = [PSCustomObject]@{
    generatedAt            = [datetime]::UtcNow.ToString('o')
    ok                     = $ok
    greenSlices            = $greenSlicesList
    totalTests             = $discovered.Count
    greenOkCount           = $greenOkCount
    redOkCount             = $redOkCount
    earlyGreen             = $earlyGreenArr
    earlyGreenCount        = $earlyGreenArr.Count
    passedEmptyCount       = $earlyGreenArr.Count
    greenFailed            = $greenFailedArr
    greenFailedCount       = $greenFailedArr.Count
    wrongReasonCount       = $wrongReason
    missingExecutedCount   = $missingExecuted
    extraExecutedTests     = $extraExecuted
    frozenBase             = $resolvedFrozenBase
    frozenDiff             = $frozenDiff
    todoBySlice            = $todoBySlice
    todoBaseline           = $resolvedTodoBaseline
    todoBaselineMismatches = $todoBaselineMismatches
    staticViolations       = $staticViolations
    countsBySlice          = $countsBySlice
    countsById             = $countsById
    contractCoverage       = $contractCoverage
    tests                  = $reportTests
}

$outDir = Join-Path $repoRoot 'target\sky-red'
[IO.Directory]::CreateDirectory($outDir) | Out-Null
$outFile = Join-Path $outDir 'report.json'
[IO.File]::WriteAllText($outFile, ($report | ConvertTo-Json -Depth 6), $utf8)

Write-Output "sky-red report written to $outFile"
Write-Output ("Summary: total={0}, green_ok={1}, red_ok={2}, early_green={3}, green_failed={4}, wrong_reason={5}, missing={6}, extra={7}, frozen_diff={8}, todo_mismatch={9}, static_violations={10}" -f `
    $report.totalTests, $greenOkCount, $redOkCount, $earlyGreenArr.Count, $greenFailedArr.Count, $wrongReason, $missingExecuted, $extraExecuted.Count, $frozenDiff.Count, $todoBaselineMismatches.Count, $staticViolations.Count)

if (-not $ok) {
    foreach ($bad in ($reportTests | Where-Object { $_.outcome -notin @('red_ok', 'green_ok') })) {
        Write-Output "FAIL [$($bad.outcome)] $($bad.test) ($($bad.slice):$($bad.id)): $($bad.reasonDetail)"
    }
    if ($extraExecuted.Count -gt 0) {
        Write-Output "FAIL [extra_executed]: $($extraExecuted -join ', ')"
    }
    if ($missingContractIds.Count -gt 0) {
        Write-Output "FAIL [uncovered_contract_ids]: $($missingContractIds -join ', ')"
    }
    if ($frozenDiff.Count -gt 0) {
        Write-Output "FAIL [frozen_diff]: $($frozenDiff -join ', ')"
    }
    foreach ($mm in $todoBaselineMismatches) {
        Write-Output "FAIL [todo_baseline_mismatch]: slice $($mm.slice) baseline=$($mm.baseline) actual=$($mm.actual)"
    }
    foreach ($sv in $staticViolations) {
        Write-Output "FAIL [static_violation]: $sv"
    }
    exit 1
}

if ($greenSlicesList.Count -gt 0) {
    Write-Output ("sky-red verification passed: green slices [{0}] passed ({1} green_ok) and remaining tests failed as expected ({2} red_ok)." -f `
        ($greenSlicesList -join ', '), $greenOkCount, $redOkCount)
} else {
    Write-Output 'sky-red verification passed: every test failed for the expected reason and none passed.'
}
exit 0
