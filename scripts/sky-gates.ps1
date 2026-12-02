[CmdletBinding()]
param(
    [ValidateSet('quick', 'full')]
    [string]$Set = 'quick',
    [string[]]$GreenSlices = @(),
    [string]$FrozenBase = '',
    [string]$TodoBaseline = '',
    [string]$Tests = '-p ikore-sky'
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$utf8 = [Text.UTF8Encoding]::new($false)

# Normalize -GreenSlices (handles comma-separated values passed via -File).
$greenList = New-Object System.Collections.Generic.List[string]
$greenSeen = New-Object System.Collections.Generic.HashSet[string]
foreach ($rawSlice in @($GreenSlices | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })) {
    if ($greenSeen.Add($rawSlice)) {
        $greenList.Add($rawSlice)
    }
}
$normalizedGreenSlices = $greenList.ToArray()

# Default -TodoBaseline and -FrozenBase from scripts/sky-red-todo-baseline.json when omitted.
$resolvedTodoBaseline = if ($TodoBaseline -and $TodoBaseline.Trim() -ne '') {
    $TodoBaseline.Trim()
} else {
    'scripts/sky-red-todo-baseline.json'
}
$baselineFullPath = if ([IO.Path]::IsPathRooted($resolvedTodoBaseline)) {
    $resolvedTodoBaseline
} else {
    Join-Path $repoRoot $resolvedTodoBaseline
}
if (-not (Test-Path -LiteralPath $baselineFullPath)) {
    throw "Todo baseline file not found: $baselineFullPath"
}

$resolvedFrozenBase = if ($FrozenBase -and $FrozenBase.Trim() -ne '') {
    $FrozenBase.Trim()
} else {
    $baselineJson = [IO.File]::ReadAllText($baselineFullPath) | ConvertFrom-Json
    if (-not $baselineJson.frozenBase) {
        throw "Todo baseline file '$baselineFullPath' does not define 'frozenBase' and -FrozenBase was not passed."
    }
    [string]$baselineJson.frozenBase
}

Push-Location $repoRoot
try {
    $headSha = (& git rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0) {
        throw 'Failed to resolve git HEAD.'
    }

    $outDir = Join-Path $repoRoot 'target\sky-gates'
    [IO.Directory]::CreateDirectory($outDir) | Out-Null
    $stamp = [datetime]::UtcNow.ToString('yyyyMMdd-HHmmss')
    $outFile = Join-Path $outDir "${stamp}-${Set}.json"

    $steps = New-Object System.Collections.Generic.List[object]

    function Write-GateReport {
        param([bool]$AllOk)
        $payload = [PSCustomObject]@{
            generatedAt  = [datetime]::UtcNow.ToString('o')
            head         = $headSha
            set          = $Set
            ok           = $AllOk
            greenSlices  = $normalizedGreenSlices
            frozenBase   = $resolvedFrozenBase
            todoBaseline = $resolvedTodoBaseline
            tests        = $Tests
            steps        = $steps.ToArray()
        }
        [IO.File]::WriteAllText($outFile, ($payload | ConvertTo-Json -Depth 5), $utf8)
    }

    function Invoke-GateStep {
        param(
            [string]$Label,
            [string]$Kind,
            [string[]]$CommandArgs
        )
        Write-Output "=== RUNNING: $Label ==="
        $started = [datetime]::UtcNow
        if ($Kind -eq 'cargo') {
            & cargo @CommandArgs
        } elseif ($Kind -eq 'ps1') {
            & powershell.exe -NoProfile -ExecutionPolicy Bypass -File @CommandArgs
        } else {
            throw "Unknown gate step kind: $Kind"
        }
        $code = $LASTEXITCODE
        $elapsed = [math]::Round(([datetime]::UtcNow - $started).TotalSeconds, 3)
        $steps.Add([PSCustomObject]@{
            label    = $Label
            exitCode = $code
            seconds  = $elapsed
        })
        Write-GateReport -AllOk ($code -eq 0)
        Write-Output "=== FINISHED ($code) in $([math]::Round($elapsed, 1))s: $Label ==="
        if ($code -ne 0) {
            Write-Output "Gate report written to $outFile"
            exit $code
        }
    }

    # --- Quick set ---
    Invoke-GateStep -Label 'Gate 1: cargo fmt --all -- --check' -Kind 'cargo' -CommandArgs @('fmt', '--all', '--', '--check')
    Invoke-GateStep -Label 'Gate 2: cargo clippy --workspace --all-targets --locked -- -D warnings' -Kind 'cargo' -CommandArgs @('clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings')
    Invoke-GateStep -Label 'Quick: scripts/check-crate-boundaries.ps1' -Kind 'ps1' -CommandArgs @((Join-Path $repoRoot 'scripts\check-crate-boundaries.ps1'))

    $skyRedArgs = New-Object System.Collections.Generic.List[string]
    $skyRedArgs.Add((Join-Path $repoRoot 'scripts\sky-red.ps1'))
    if ($normalizedGreenSlices.Count -gt 0) {
        $skyRedArgs.Add('-GreenSlices')
        $skyRedArgs.Add(($normalizedGreenSlices -join ','))
    }
    $skyRedArgs.Add('-FrozenBase')
    $skyRedArgs.Add($resolvedFrozenBase)
    $skyRedArgs.Add('-TodoBaseline')
    $skyRedArgs.Add($resolvedTodoBaseline)
    $skyRedLabel = if ($normalizedGreenSlices.Count -gt 0) {
        "Quick: scripts/sky-red.ps1 -GreenSlices $($normalizedGreenSlices -join ',') -FrozenBase $resolvedFrozenBase -TodoBaseline $resolvedTodoBaseline"
    } else {
        "Quick: scripts/sky-red.ps1 -FrozenBase $resolvedFrozenBase -TodoBaseline $resolvedTodoBaseline"
    }
    Invoke-GateStep -Label $skyRedLabel -Kind 'ps1' -CommandArgs $skyRedArgs.ToArray()

    $testItems = @($Tests -split ';' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    foreach ($item in $testItems) {
        $tokens = @($item -split '\s+' | Where-Object { $_ })
        $testArgs = New-Object System.Collections.Generic.List[string]
        $testArgs.Add('test')
        $testArgs.Add('--locked')
        foreach ($tok in $tokens) {
            $testArgs.Add($tok)
        }
        $testArgs.Add('--')
        $testArgs.Add('--test-threads=2')
        Invoke-GateStep -Label "Quick: cargo test --locked $item -- --test-threads=2" -Kind 'cargo' -CommandArgs $testArgs.ToArray()
    }

    # --- Full set (remaining Gates 3..10; Gates 1 and 2 already ran in quick) ---
    if ($Set -eq 'full') {
        $fullGates = @(
            @{
                label = 'Gate 3: cargo clippy -p ikore-core --features bench-hooks --all-targets --locked -- -D warnings'
                args  = @('clippy', '-p', 'ikore-core', '--features', 'bench-hooks', '--all-targets', '--locked', '--', '-D', 'warnings')
            },
            @{
                label = 'Gate 4: cargo clippy -p ikore-test-support --features sky-baseline --all-targets --locked -- -D warnings'
                args  = @('clippy', '-p', 'ikore-test-support', '--features', 'sky-baseline', '--all-targets', '--locked', '--', '-D', 'warnings')
            },
            @{
                label = 'Gate 5: cargo test --locked -p ikore-test-support --lib sky_bench -- --test-threads=2'
                args  = @('test', '--locked', '-p', 'ikore-test-support', '--lib', 'sky_bench', '--', '--test-threads=2')
            },
            @{
                label = 'Gate 6: cargo test --locked -p ikore-test-support --features sky-baseline --lib sky_bench -- --test-threads=2'
                args  = @('test', '--locked', '-p', 'ikore-test-support', '--features', 'sky-baseline', '--lib', 'sky_bench', '--', '--test-threads=2')
            },
            @{
                label = 'Gate 7: cargo test --locked -p ikore-core --features bench-hooks --lib benchmark_query_is_scoped_to_the_wrapped_stage'
                args  = @('test', '--locked', '-p', 'ikore-core', '--features', 'bench-hooks', '--lib', 'benchmark_query_is_scoped_to_the_wrapped_stage')
            },
            @{
                label = "Gate 8: cargo nextest run --locked --workspace -E 'package(ikore-test-support) | package(ikore-ui)'"
                args  = @('nextest', 'run', '--locked', '--workspace', '-E', 'package(ikore-test-support) | package(ikore-ui)')
            },
            @{
                label = "Gate 9: cargo nextest run --locked --workspace -E 'package(ikore-core) & kind(lib)'"
                args  = @('nextest', 'run', '--locked', '--workspace', '-E', 'package(ikore-core) & kind(lib)')
            },
            @{
                label = 'Gate 10: cargo nextest run --locked --workspace'
                args  = @('nextest', 'run', '--locked', '--workspace')
            },
            @{
                label = 'Gate 10 (doctests): cargo test --locked --workspace --doc'
                args  = @('test', '--locked', '--workspace', '--doc')
            }
        )
        foreach ($gate in $fullGates) {
            Invoke-GateStep -Label $gate.label -Kind 'cargo' -CommandArgs $gate.args
        }
    }

    Write-GateReport -AllOk $true
    Write-Output "Gate report written to $outFile"
    Write-Output "All sky-gates ($Set) passed."
    exit 0
}
finally {
    Pop-Location
}
