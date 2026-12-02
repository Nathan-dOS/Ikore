[CmdletBinding()]
param(
    [ValidateSet('fake', 'claude', 'codex', 'gemini', 'opencode', 'antigravity')]
    [string]$Backend = 'fake',
    [string]$CliPath = '',
    [int]$TimeoutSecs = 180,
    [string]$Query = 'how shipping is added',
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$utf8 = [Text.UTF8Encoding]::new($false)

if ($Backend -notin @('fake', 'claude')) {
    throw "Backend '$Backend' is not implemented in Layer 4.0 skeleton (only 'claude' and 'fake' are wired here; remaining backends belong to slice 4e)."
}

function Invoke-DriverWithSwitch {
    param(
        [string]$ExePath,
        [string[]]$ArgList,
        [string]$WorkingDirectory
    )
    $escaped = @($ArgList | ForEach-Object {
        if ($_ -match '[\s"]') {
            '"' + ($_ -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
        } else {
            $_
        }
    })
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $ExePath
    $psi.Arguments = ($escaped -join ' ')
    $psi.WorkingDirectory = $WorkingDirectory
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $psi.EnvironmentVariables['IKORE_SKY_SKELETON'] = '1'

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

function Get-ResidualBridgePids {
    param([string]$BridgeExePath)
    $normalized = [IO.Path]::GetFullPath($BridgeExePath)
    $pids = New-Object System.Collections.Generic.List[int]
    $procs = Get-CimInstance Win32_Process -Filter "Name='ikore-mcp.exe'" -ErrorAction SilentlyContinue
    foreach ($p in $procs) {
        if ($p.ExecutablePath -and ([IO.Path]::GetFullPath($p.ExecutablePath) -ieq $normalized)) {
            $pids.Add([int]$p.ProcessId)
        }
    }
    return ,$pids.ToArray()
}

$resolvedCliPath = ''
if ($Backend -eq 'claude') {
    if ($CliPath -and $CliPath.Trim() -ne '') {
        $resolvedCliPath = (Resolve-Path -LiteralPath $CliPath.Trim()).Path
    } else {
        $cmd = Get-Command 'claude' -ErrorAction SilentlyContinue
        if (-not $cmd -or -not $cmd.Source) {
            throw 'Could not locate claude CLI on PATH. Pass -CliPath <absolute-path>.'
        }
        $resolvedCliPath = $cmd.Source
    }
}

Push-Location $repoRoot
try {
    Write-Output 'Building ikore-mcp bridge and sky_skeleton_cli driver...'
    & cargo build --locked --offline -p ikore-mcp
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & cargo build --locked -p ikore-core --example sky_skeleton_cli
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $bridgeBuilt = Join-Path $repoRoot 'target\debug\ikore-mcp.exe'
    $driverBuilt = Join-Path $repoRoot 'target\debug\examples\sky_skeleton_cli.exe'
    if (-not (Test-Path -LiteralPath $bridgeBuilt)) { throw "Built bridge not found: $bridgeBuilt" }
    if (-not (Test-Path -LiteralPath $driverBuilt)) { throw "Built driver not found: $driverBuilt" }

    $tempRoot = Join-Path ([IO.Path]::GetTempPath()) ("ikore-sky-4.0-" + [guid]::NewGuid().ToString('N'))
    $fullTemp = [IO.Path]::GetFullPath($tempRoot)
    $fullRepo = [IO.Path]::GetFullPath($repoRoot)
    if ($fullTemp.StartsWith($fullRepo, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Refusing to stage skeleton run inside the Ikore repository: $fullTemp"
    }

    $checkoutDir = Join-Path $fullTemp 'checkout'
    $binDir = Join-Path $fullTemp 'bin'
    $copiedBridge = Join-Path $binDir 'ikore-mcp.exe'
    $promptFile = Join-Path $fullTemp 'prompt.txt'

    $stamp = [datetime]::UtcNow.ToString('yyyyMMdd-HHmmss')
    $suffix = if ($DryRun) { "${Backend}-dryrun" } else { $Backend }
    $outDir = Join-Path $repoRoot "target\sky-4.0\${stamp}-${suffix}"
    [IO.Directory]::CreateDirectory($outDir) | Out-Null

    $statusBefore = (& git status --porcelain | Out-String)
    if ($LASTEXITCODE -ne 0) { throw 'Failed to capture git status before skeleton CLI run.' }

    $tempCleaned = $false
    try {
        [IO.Directory]::CreateDirectory($checkoutDir) | Out-Null
        [IO.Directory]::CreateDirectory($binDir) | Out-Null
        Copy-Item -Recurse -Force (Join-Path $repoRoot 'crates\ikore-sky\tests\fixtures\observatory') (Join-Path $checkoutDir 'observatory')
        Copy-Item -Recurse -Force (Join-Path $repoRoot 'crates\ikore-sky\tests\fixtures\code') (Join-Path $checkoutDir 'code')
        Copy-Item -Force $bridgeBuilt $copiedBridge

        $promptText = @(
            'Use the search tool from the ikore MCP server exactly once with type "project" and query "how shipping is added".',
            'Reply with only the ID of the top matching Star returned by the tool.'
        ) -join ' '
        [IO.File]::WriteAllText($promptFile, $promptText + "`n", $utf8)

        $driverArgs = New-Object System.Collections.Generic.List[string]
        $driverArgs.Add('--checkout')
        $driverArgs.Add($checkoutDir)
        $driverArgs.Add('--bridge')
        $driverArgs.Add($copiedBridge)
        $driverArgs.Add('--backend')
        $driverArgs.Add($Backend)
        if ($Backend -eq 'claude') {
            $driverArgs.Add('--cli')
            $driverArgs.Add($resolvedCliPath)
        }
        $driverArgs.Add('--prompt-file')
        $driverArgs.Add($promptFile)
        $driverArgs.Add('--out')
        $driverArgs.Add($outDir)
        $driverArgs.Add('--timeout-secs')
        $driverArgs.Add([string]$TimeoutSecs)
        $driverArgs.Add('--query')
        $driverArgs.Add($Query)
        if ($DryRun) {
            $driverArgs.Add('--dry-run')
        }

        Write-Output "Running sky_skeleton_cli (backend=$Backend, dryRun=$($DryRun.IsPresent), staging=$checkoutDir, out=$outDir)..."
        $run = Invoke-DriverWithSwitch -ExePath $driverBuilt -ArgList $driverArgs.ToArray() -WorkingDirectory $fullTemp
        if ($run.StdOut.Trim() -ne '') { Write-Output $run.StdOut.TrimEnd() }
        if ($run.StdErr.Trim() -ne '') { Write-Output "STDERR: $($run.StdErr.TrimEnd())" }

        # Verify no copied ikore-mcp bridge process remains alive (up to 10s).
        $residualPids = @()
        $deadline = [datetime]::UtcNow.AddSeconds(10)
        while ([datetime]::UtcNow -lt $deadline) {
            $residualPids = Get-ResidualBridgePids -BridgeExePath $copiedBridge
            if ($residualPids.Count -eq 0) { break }
            Start-Sleep -Milliseconds 100
        }

        $statusAfter = (& git status --porcelain | Out-String)
        $repoStatusUnchanged = ($statusBefore -ceq $statusAfter)

        $driverResult = $null
        $resultPath = Join-Path $outDir 'result.json'
        $dryRunPath = Join-Path $outDir 'dry-run.json'
        if (Test-Path -LiteralPath $resultPath) {
            $driverResult = [IO.File]::ReadAllText($resultPath) | ConvertFrom-Json
        } elseif (Test-Path -LiteralPath $dryRunPath) {
            $driverResult = [IO.File]::ReadAllText($dryRunPath) | ConvertFrom-Json
        }

        $summary = [PSCustomObject]@{
            generatedAt         = [datetime]::UtcNow.ToString('o')
            backend             = $Backend
            dryRun              = $DryRun.IsPresent
            driverExitCode      = $run.ExitCode
            residualBridgePids  = $residualPids
            repoStatusUnchanged = $repoStatusUnchanged
            outDir              = $outDir
            driverResult        = $driverResult
        }
        $summaryPath = Join-Path $outDir 'summary.json'
        [IO.File]::WriteAllText($summaryPath, ($summary | ConvertTo-Json -Depth 8), $utf8)
        Write-Output "Summary written to $summaryPath"

        if ($run.ExitCode -ne 0) {
            throw "sky_skeleton_cli failed with exit code $($run.ExitCode). Inspect $outDir."
        }
        if ($residualPids.Count -gt 0) {
            throw "Residual ikore-mcp bridge process(es) still running: $($residualPids -join ', ')"
        }
        if (-not $repoStatusUnchanged) {
            throw 'Repository git status changed during skeleton CLI run!'
        }
    }
    finally {
        if (Test-Path -LiteralPath $fullTemp) {
            Remove-Item -Recurse -Force -LiteralPath $fullTemp -ErrorAction SilentlyContinue
            $tempCleaned = -not (Test-Path -LiteralPath $fullTemp)
        }
    }
    Write-Output "sky-skeleton-cli ($Backend, dryRun=$($DryRun.IsPresent)) completed cleanly (tempCleaned=$tempCleaned)."
    exit 0
}
finally {
    Pop-Location
}
