[CmdletBinding()]
param(
    # fast     : agent/dev loop. fmt, crate boundaries, Clippy, then the affected
    #            packages' tests under the nextest `fast` profile (slow tests excluded).
    # affected : the same, but every test of the affected packages, plus their doctests.
    # full     : every test in the workspace (nextest) plus all doctests.
    #            The release build, smoke and audits stay in gate-stage7.ps1.
    [ValidateSet('fast', 'affected', 'full')]
    [string]$Tier = 'fast',
    # Git ref the change is compared against. Default: merge-base with origin/main.
    [string]$Base = '',
    # Print the selection and the commands without running them.
    [switch]$ListOnly,
    # Skip fmt/boundaries/Clippy (tests only).
    [switch]$TestsOnly,
    # CI can split nextest across runners. The first slice also runs doctests.
    [ValidatePattern('^[1-9][0-9]*/[1-9][0-9]*$')]
    [string]$Partition = '',
    # Crates you changed, instead of the git diff (comma-separated or repeated),
    # e.g. -Crates ikore-ui. Their dependents are added, as for a diff.
    [string[]]$Crates = @()
)

$ErrorActionPreference = 'Stop'
if ($Partition -and $Tier -ne 'full') {
    throw '-Partition requires -Tier full.'
}
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$utf8 = [Text.UTF8Encoding]::new($false)
. (Join-Path $PSScriptRoot 'test-temp.ps1')

# Files outside crates/ that can change the build or test behaviour of every crate.
$globalTriggers = @(
    '^Cargo\.toml$',
    '^Cargo\.lock$',
    '^rust-toolchain\.toml$',
    '^clippy\.toml$',
    '^\.cargo/',
    '^\.config/nextest\.toml$',
    '^third_party/'
)

function Get-ChangedFiles([string]$baseRef) {
    $files = New-Object System.Collections.Generic.List[string]
    foreach ($line in @(& git diff --name-only $baseRef --)) { if ($line) { $files.Add($line) } }
    if ($LASTEXITCODE -ne 0) { throw "git diff against '$baseRef' failed." }
    foreach ($line in @(& git ls-files --others --exclude-standard)) { if ($line) { $files.Add($line) } }
    if ($LASTEXITCODE -ne 0) { throw 'git ls-files failed.' }
    return @($files | Sort-Object -Unique)
}

function Get-WorkspaceGraph {
    $text = (& cargo metadata --locked --offline --no-deps --format-version 1 | Out-String)
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed.' }
    $metadata = $text | ConvertFrom-Json
    $root = ([string]$metadata.workspace_root).Replace('\', '/').TrimEnd('/') + '/'
    $packages = @{}
    foreach ($package in $metadata.packages) {
        $manifestDir = ([IO.Path]::GetDirectoryName([string]$package.manifest_path)).Replace('\', '/') + '/'
        $relativeDir = $manifestDir.Substring($root.Length)
        $localDeps = @($package.dependencies | Where-Object { $_.path } | ForEach-Object { [string]$_.name })
        $packages[[string]$package.name] = [pscustomobject]@{
            Name = [string]$package.name
            Dir  = $relativeDir
            Deps = $localDeps
            # Only library targets have doctests; `cargo test --doc -p <bin-only>` fails.
            HasLib = [bool](@($package.targets | Where-Object { @($_.kind) -contains 'lib' }).Count)
        }
    }
    return $packages
}

function Get-AffectedPackages($packages, [string[]]$changedFiles) {
    $direct = New-Object System.Collections.Generic.HashSet[string]
    foreach ($file in $changedFiles) {
        foreach ($pattern in $globalTriggers) {
            if ($file -match $pattern) { return @($packages.Keys | Sort-Object) }
        }
        foreach ($package in $packages.Values) {
            if ($package.Dir -and $file.StartsWith($package.Dir)) { [void]$direct.Add($package.Name) }
        }
    }
    return Get-WithDependents $packages @($direct)
}

function Get-WithDependents($packages, [string[]]$direct) {
    # Reverse closure over normal, build and dev edges: a dependent's tests may
    # exercise the changed crate.
    $affected = New-Object System.Collections.Generic.HashSet[string]
    $queue = New-Object System.Collections.Generic.Queue[string]
    foreach ($name in $direct) { [void]$affected.Add($name); $queue.Enqueue($name) }
    while ($queue.Count -gt 0) {
        $current = $queue.Dequeue()
        foreach ($package in $packages.Values) {
            if ($package.Deps -contains $current -and $affected.Add($package.Name)) {
                $queue.Enqueue($package.Name)
            }
        }
    }
    return @($affected | Sort-Object)
}

Push-Location $repoRoot
try {
    $headSha = (& git rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Failed to resolve git HEAD.' }

    $packages = Get-WorkspaceGraph
    $resolvedBase = ''
    $changed = @()
    $crateList = @($Crates | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    if ($Tier -eq 'full') {
        $selected = @($packages.Keys | Sort-Object)
    } elseif ($crateList.Count -gt 0) {
        foreach ($name in $crateList) {
            if (-not $packages.ContainsKey($name)) { throw "Unknown crate '$name'. Known: $(@($packages.Keys | Sort-Object) -join ', ')" }
        }
        $selected = Get-WithDependents $packages $crateList
    } else {
        $resolvedBase = if ($Base) { $Base } else { (& git merge-base HEAD origin/main).Trim() }
        if ($LASTEXITCODE -ne 0 -or -not $resolvedBase) { throw 'Could not resolve the base ref; pass -Base.' }
        $changed = Get-ChangedFiles $resolvedBase
        $selected = Get-AffectedPackages $packages $changed
    }

    Write-Output "Tier: $Tier"
    if ($resolvedBase) { Write-Output "Base: $resolvedBase ($($changed.Count) changed file(s))" }
    Write-Output ("Packages: " + $(if ($selected.Count) { $selected -join ', ' } else { '(none)' }))

    $nextestProfile = if ($Tier -eq 'fast') { 'fast' } else { 'default' }
    $filter = (@($selected | ForEach-Object { "package($_)" }) -join ' | ')

    $plan = New-Object System.Collections.Generic.List[object]
    if (-not $TestsOnly) {
        $plan.Add(@{ label = 'fmt'; kind = 'cargo'; args = @('fmt', '--all', '--', '--check') })
        $plan.Add(@{ label = 'crate boundaries'; kind = 'ps1'; args = @((Join-Path $PSScriptRoot 'check-crate-boundaries.ps1')) })
        if ($selected.Count -gt 0) {
            # Workspace-wide on purpose: unchanged crates are cached, and the
            # feature set stays identical to the full gate (no extra rebuilds).
            $plan.Add(@{ label = 'clippy'; kind = 'cargo'; args = @('clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings') })
        }
    }
    if ($selected.Count -gt 0) {
        # Always build with --workspace and select with a filterset, so the
        # feature unification matches the full gate and nothing is rebuilt twice.
        $nextestArgs = @('nextest', 'run', '--locked', '--workspace', '--profile', $nextestProfile)
        if ($Tier -ne 'full') { $nextestArgs += @('-E', $filter) }
        if ($Partition) { $nextestArgs += @('--partition', "slice:$Partition") }
        $plan.Add(@{ label = "nextest ($nextestProfile)"; kind = 'cargo'; args = $nextestArgs })
        # Doctests are few; run them workspace-wide so `-p` never changes the
        # unified feature set (a lone `-p ikore-core` would rebuild ikore-core).
        $docPackages = @($selected | Where-Object { $packages[$_].HasLib })
        if ($Tier -ne 'fast' -and $docPackages.Count -gt 0 -and
            (-not $Partition -or $Partition.StartsWith('1/'))) {
            $plan.Add(@{ label = 'doctests'; kind = 'cargo'; args = @('test', '--locked', '--workspace', '--doc') })
        }
    }

    if ($ListOnly) {
        foreach ($step in $plan) {
            $shown = @($step.args | ForEach-Object { if ($_ -match '[\s|()]') { "'$_'" } else { $_ } }) -join ' '
            if ($step.kind -eq 'cargo') { Write-Output "  cargo $shown" } else { Write-Output "  $shown" }
        }
        exit 0
    }

    $outDir = Join-Path $repoRoot 'target\test-tier'
    [IO.Directory]::CreateDirectory($outDir) | Out-Null
    $outFile = Join-Path $outDir ("{0}-{1}.json" -f [datetime]::UtcNow.ToString('yyyyMMdd-HHmmss'), $Tier)
    $steps = New-Object System.Collections.Generic.List[object]
    $allOk = $true

    $testTemp = Start-IkoreTestTemp
    try {
    foreach ($step in $plan) {
        Write-Output "`n=== $($step.label) ==="
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $global:LASTEXITCODE = 0
        if ($step.kind -eq 'cargo') {
            & cargo @($step.args)
        } else {
            & powershell.exe -NoProfile -ExecutionPolicy Bypass -File @($step.args)
        }
        $code = $LASTEXITCODE
        $timer.Stop()
        $steps.Add([pscustomobject]@{ label = $step.label; exitCode = $code; seconds = [math]::Round($timer.Elapsed.TotalSeconds, 3) })
        Write-Output ("=== {0}: exit {1} in {2:N1} s ===" -f $step.label, $code, $timer.Elapsed.TotalSeconds)
        if ($code -ne 0) { $allOk = $false; break }
    }
    }
    finally {
        Stop-IkoreTestTemp $testTemp
    }

    $report = [pscustomobject]@{
        generatedAt = [datetime]::UtcNow.ToString('o')
        head        = $headSha
        tier        = $Tier
        partition   = $Partition
        base        = $resolvedBase
        packages    = $selected
        ok          = $allOk
        steps       = $steps.ToArray()
    }
    [IO.File]::WriteAllText($outFile, ($report | ConvertTo-Json -Depth 5), $utf8)
    Write-Output "`nReport: $outFile"
    if (-not $allOk) { exit 1 }
    Write-Output "Tier '$Tier' passed."
    exit 0
}
finally {
    Pop-Location
}
