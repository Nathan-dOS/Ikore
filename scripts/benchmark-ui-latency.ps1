[CmdletBinding()]
param(
    [string]$BinaryPath = '',
    [string]$OutputPath = '',
    [ValidateSet('idle', 'dock-closed', 'dock-three-streams', 'agent-dock-streams', 'agents-canvas-physics', 'shell-single-page', 'pipelines-v4-scale', 'review-large-diff', 'companion-scale', 'pulsations-scale', 'home-scale', 'forge-scale', 'logs-scale', 'observatory-scale', 'workspace-scale', 'notes-scale', 'rail-live', 'appearance-preview', 'appearance-apply')]
    [string]$Scenario = 'idle',
    [ValidatePattern('^\d{3,4}x\d{3,4}$')]
    [string]$WindowSize = '1440x900',
    [ValidateRange(20, 2000)]
    [int]$Samples = 140,
    [ValidateRange(1, 1000)]
    [int]$WarmupSamples = 20,
    [ValidateRange(5, 120)]
    [int]$TimeoutSeconds = 30,
    [switch]$EnforceThresholds,
    # The idle report of this session. Left out, a scenario measures idle first.
    [string]$IdleReport = '',
    # The profile the scenario is drawn with (4G). Left out, the look of the app.
    [ValidateSet('', 'ikore-default', 'industrial', 'modern', 'compact', 'comfortable', 'high-contrast')]
    [string]$Look = ''
)

$ErrorActionPreference = 'Stop'
$repositoryRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if ([string]::IsNullOrWhiteSpace($BinaryPath)) {
    $BinaryPath = Join-Path $repositoryRoot 'target\release\ikore.exe'
}
if ([string]::IsNullOrWhiteSpace($OutputPath)) {
    $OutputPath = Join-Path $repositoryRoot 'target\stage6\ui-latency.json'
}
$resolvedBinary = (Resolve-Path -LiteralPath $BinaryPath).Path
$resolvedOutput = [System.IO.Path]::GetFullPath($OutputPath)
. (Join-Path $PSScriptRoot 'lib\latency-verdict.ps1')
if ($Scenario -ne 'idle' -and [string]::IsNullOrWhiteSpace($IdleReport)) {
    $IdleReport = [System.IO.Path]::ChangeExtension($resolvedOutput, $null).TrimEnd('.') + '-idle.json'
    & $PSCommandPath -BinaryPath $resolvedBinary -OutputPath $IdleReport -Scenario idle `
        -WindowSize $WindowSize -Samples $Samples -WarmupSamples $WarmupSamples `
        -TimeoutSeconds $TimeoutSeconds -Look $Look | Out-Null
}
$idleP95 = $null
if (-not [string]::IsNullOrWhiteSpace($IdleReport)) {
    $idle = Get-Content -LiteralPath $IdleReport -Raw | ConvertFrom-Json
    if ($idle.scenario -ne 'idle' -or $idle.status -ne 'completed') {
        throw "$IdleReport is not a completed idle report."
    }
    $idleP95 = [double]$idle.p95Ms
}

if ($null -eq ('IkoreUiBenchmark.NativeWindow' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

namespace IkoreUiBenchmark
{
    public static class NativeWindow
    {
        private delegate bool EnumWindowsCallback(IntPtr window, IntPtr parameter);
        [DllImport("user32.dll")]
        private static extern bool EnumWindows(EnumWindowsCallback callback, IntPtr parameter);
        [DllImport("user32.dll")]
        private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);
        [DllImport("user32.dll")]
        private static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32.dll", SetLastError = true)]
        private static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);

        public static IntPtr FindVisibleForProcess(uint processId)
        {
            IntPtr result = IntPtr.Zero;
            EnumWindows(delegate(IntPtr window, IntPtr parameter)
            {
                uint owner;
                GetWindowThreadProcessId(window, out owner);
                if (owner == processId && IsWindowVisible(window))
                {
                    result = window;
                    return false;
                }
                return true;
            }, IntPtr.Zero);
            return result;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct Rect { public int Left, Top, Right, Bottom; }
        [DllImport("user32.dll")]
        private static extern bool GetClientRect(IntPtr window, out Rect rect);
        [DllImport("user32.dll")]
        private static extern uint GetDpiForWindow(IntPtr window);
        [DllImport("user32.dll")]
        private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);

        private static volatile bool walking;

        /// Moves the pointer of that window, and only of that window, over the rail and the quota
        /// rings (`rail-live`): down and up the rail, over the rings, and between two of them. The
        /// scenario itself opens the cards. The mouse of the machine is not touched.
        public static void StartWalk(uint processId)
        {
            walking = true;
            var thread = new System.Threading.Thread(delegate()
            {
                SetThreadDpiAwarenessContext(new IntPtr(-4));
                var clock = System.Diagnostics.Stopwatch.StartNew();
                IntPtr window = IntPtr.Zero;
                while (walking && clock.ElapsedMilliseconds < 120000)
                {
                    if (window == IntPtr.Zero) { window = FindVisibleForProcess(processId); }
                    Rect area;
                    if (window != IntPtr.Zero && GetClientRect(window, out area))
                    {
                        double scale = GetDpiForWindow(window) / 96.0;
                        double height = area.Bottom / scale;
                        double at = (clock.ElapsedMilliseconds % 3400) / 1000.0;
                        double x = 37, y = 22;
                        if (at < 0.8) { y = 60 + at / 0.8 * (height - 100); }
                        else if (at < 1.6) { y = 60 + (1.6 - at) / 0.8 * (height - 100); }
                        else if (at < 2.0) { x = 37 + (at - 1.6) / 0.4 * 88; }
                        else if (at < 2.6) { x = 81; }
                        else { x = 37 + 88 * ((int)((at - 2.6) / 0.2) % 2); }
                        const uint WmMouseMove = 0x0200;
                        int packed = ((int)(y * scale) << 16) | ((int)(x * scale) & 0xFFFF);
                        PostMessage(window, WmMouseMove, IntPtr.Zero, new IntPtr(packed));
                    }
                    System.Threading.Thread.Sleep(8);
                }
            });
            thread.IsBackground = true;
            thread.Start();
        }

        public static void StopWalk() { walking = false; }

        public static bool RequestClose(IntPtr window)
        {
            const uint WmClose = 0x0010;
            return PostMessage(window, WmClose, IntPtr.Zero, IntPtr.Zero);
        }
    }
}
'@
}

$stageRoot = Join-Path $repositoryRoot 'target\stage6'
$runtimeRoot = Join-Path $stageRoot 'ui-latency-runtime'
New-Item -ItemType Directory -Path $runtimeRoot -Force | Out-Null
$runtimeDirectory = Join-Path $runtimeRoot ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $runtimeDirectory | Out-Null
New-Item -ItemType Directory -Path ([System.IO.Path]::GetDirectoryName($resolvedOutput)) -Force | Out-Null
Remove-Item -LiteralPath $resolvedOutput -Force -ErrorAction SilentlyContinue

$previousDataDirectory = if ($env:IKORE_DATA_DIR) { $env:IKORE_DATA_DIR } else { $env:HVC_DATA_DIR }
$previousReport = if ($env:IKORE_BENCHMARK_UI_REPORT) { $env:IKORE_BENCHMARK_UI_REPORT } else { $env:HVC_BENCHMARK_UI_REPORT }
$previousSamples = if ($env:IKORE_BENCHMARK_UI_SAMPLES) { $env:IKORE_BENCHMARK_UI_SAMPLES } else { $env:HVC_BENCHMARK_UI_SAMPLES }
$previousWarmup = if ($env:IKORE_BENCHMARK_UI_WARMUP) { $env:IKORE_BENCHMARK_UI_WARMUP } else { $env:HVC_BENCHMARK_UI_WARMUP }
$previousScenario = if ($env:IKORE_BENCHMARK_UI_SCENARIO) { $env:IKORE_BENCHMARK_UI_SCENARIO } else { $env:HVC_BENCHMARK_UI_SCENARIO }
$previousWindowSize = if ($env:IKORE_BENCHMARK_UI_WINDOW_SIZE) { $env:IKORE_BENCHMARK_UI_WINDOW_SIZE } else { $env:HVC_BENCHMARK_UI_WINDOW_SIZE }
$previousOffer = $env:IKORE_VISUAL_QA_OFFER_PROFILES
$previousFailSaves = $env:IKORE_VISUAL_QA_FAIL_SAVES
$previousLook = $env:IKORE_VISUAL_QA_PROFILE
$process = $null
$processMetrics = [System.Collections.Generic.List[object]]::new()

function Get-NearestRankPercentile {
    param(
        [double[]]$Values,
        [ValidateRange(0, 100)]
        [int]$Percentile
    )
    if ($Values.Count -eq 0) {
        return $null
    }
    $sorted = @($Values | Sort-Object)
    $index = [Math]::Ceiling(($Percentile / 100.0) * $sorted.Count) - 1
    return $sorted[[Math]::Max(0, [Math]::Min($index, $sorted.Count - 1))]
}

try {
    $env:IKORE_DATA_DIR = $runtimeDirectory
    $env:HVC_DATA_DIR = $runtimeDirectory
    $env:IKORE_BENCHMARK_UI_REPORT = $resolvedOutput
    $env:HVC_BENCHMARK_UI_REPORT = $resolvedOutput
    $env:IKORE_BENCHMARK_UI_SAMPLES = $Samples.ToString([System.Globalization.CultureInfo]::InvariantCulture)
    $env:HVC_BENCHMARK_UI_SAMPLES = $Samples.ToString([System.Globalization.CultureInfo]::InvariantCulture)
    $env:IKORE_BENCHMARK_UI_WARMUP = $WarmupSamples.ToString([System.Globalization.CultureInfo]::InvariantCulture)
    $env:HVC_BENCHMARK_UI_WARMUP = $WarmupSamples.ToString([System.Globalization.CultureInfo]::InvariantCulture)
    $env:IKORE_BENCHMARK_UI_SCENARIO = $Scenario
    $env:HVC_BENCHMARK_UI_SCENARIO = $Scenario
    # The profiles are offered only where they are measured, until 12H.
    # A demonstration opened from this shell may have left the first save failing.
    $env:IKORE_VISUAL_QA_FAIL_SAVES = ''
    $env:IKORE_VISUAL_QA_PROFILE = $Look
    $env:IKORE_VISUAL_QA_OFFER_PROFILES = if ($Scenario -like 'appearance-*') { '1' } else { '' }
    $env:IKORE_BENCHMARK_UI_WINDOW_SIZE = $WindowSize
    $env:HVC_BENCHMARK_UI_WINDOW_SIZE = $WindowSize
    # Uma janela oculta/minimizada deixa de receber animation frames no backend Win32.
    $process = Start-Process -FilePath $resolvedBinary -PassThru -WindowStyle Normal
    if ($Scenario -eq 'rail-live') {
        [IkoreUiBenchmark.NativeWindow]::StartWalk([uint32]$process.Id)
    }
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    $lastSampleAt = [DateTime]::UtcNow
    $process.Refresh()
    $lastCpu = $process.TotalProcessorTime
    $report = $null
    while ([DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 100
        $sampledAt = [DateTime]::UtcNow
        $process.Refresh()
        if ($process.HasExited) {
            throw "O binário encerrou antes de produzir o relatório de latência (exit code $($process.ExitCode)). Confirme o build com `--features visual-qa`: cargo build --release -p ikore-app --features visual-qa"
        }
        $elapsedMilliseconds = ($sampledAt - $lastSampleAt).TotalMilliseconds
        $cpuMilliseconds = ($process.TotalProcessorTime - $lastCpu).TotalMilliseconds
        if ($elapsedMilliseconds -gt 0) {
            $processMetrics.Add([pscustomobject]@{
                cpuPercentAllCores = [Math]::Round(
                    100.0 * $cpuMilliseconds / ($elapsedMilliseconds * [Environment]::ProcessorCount),
                    3
                )
                workingSetBytes = [int64]$process.WorkingSet64
                privateMemoryBytes = [int64]$process.PrivateMemorySize64
            })
        }
        $lastSampleAt = $sampledAt
        $lastCpu = $process.TotalProcessorTime
        if (Test-Path -LiteralPath $resolvedOutput -PathType Leaf) {
            try {
                $report = Get-Content -LiteralPath $resolvedOutput -Raw | ConvertFrom-Json
                if ($report.status -in @('completed', 'failed')) {
                    break
                }
            }
            catch {
                # A troca atômica do conteúdo pode ser observada entre truncate e write.
            }
        }
    }
    if ($null -eq $report -or $report.status -ne 'completed') {
        $lastStatus = if ($null -eq $report) { 'ausente' } else { $report.status }
        throw "O relatório de latência não foi concluído em $TimeoutSeconds segundos (status: $lastStatus). Confirme o build com `--features visual-qa`: cargo build --release -p ikore-app --features visual-qa"
    }

    $displayRefreshRates = try {
        @(Get-CimInstance Win32_VideoController -ErrorAction Stop |
            Where-Object { $null -ne $_.CurrentRefreshRate -and $_.CurrentRefreshRate -gt 0 } |
            ForEach-Object { [int]$_.CurrentRefreshRate } |
            Sort-Object -Unique)
    }
    catch {
        @()
    }
    $report | Add-Member -NotePropertyName displayRefreshRatesHz -NotePropertyValue $displayRefreshRates -Force
    $cpu = @($processMetrics | ForEach-Object { [double]$_.cpuPercentAllCores })
    $workingSet = @($processMetrics | ForEach-Object { [double]$_.workingSetBytes })
    $privateMemory = @($processMetrics | ForEach-Object { [double]$_.privateMemoryBytes })
    if ($Scenario -eq 'dock-three-streams' -and $report.scenario -ne $Scenario) {
        throw 'The binary did not execute the requested three-stream fixture.'
    }
    $report | Add-Member -NotePropertyName requestedScenario -NotePropertyValue $Scenario -Force
    if (-not $report.PSObject.Properties['scenario']) {
        $report | Add-Member -NotePropertyName scenario -NotePropertyValue 'idle'
    }
    $report | Add-Member -NotePropertyName processMetrics -NotePropertyValue ([pscustomobject]@{
        sampleIntervalMs = 100
        samples = $processMetrics.Count
        cpuPercentAllCores = [pscustomobject]@{
            p50 = Get-NearestRankPercentile -Values $cpu -Percentile 50
            p95 = Get-NearestRankPercentile -Values $cpu -Percentile 95
        }
        workingSetBytes = [pscustomobject]@{
            p50 = Get-NearestRankPercentile -Values $workingSet -Percentile 50
            p95 = Get-NearestRankPercentile -Values $workingSet -Percentile 95
        }
        privateMemoryBytes = [pscustomobject]@{
            p50 = Get-NearestRankPercentile -Values $privateMemory -Percentile 50
            p95 = Get-NearestRankPercentile -Values $privateMemory -Percentile 95
            last = if ($privateMemory.Count) { $privateMemory[-1] } else { $null }
        }
    }) -Force
    $verdict = Get-LatencyVerdict -P95Ms $report.p95Ms -P99Ms $report.p99Ms -IdleP95Ms $idleP95
    $ready = -not $report.PSObject.Properties['fixtureReady'] -or [bool]$report.fixtureReady
    # `appearance-*`: from a choice to the frame that shows it, against the limits of P11.
    if ($report.PSObject.Properties['choices'] -and $null -ne $report.choices) {
        $ready = $ready -and [bool]$report.choices.passed
    }
    $report | Add-Member -NotePropertyName passed -NotePropertyValue ($ready -and $verdict.passed) -Force
    $report | Add-Member -NotePropertyName idleP95Ms -NotePropertyValue $idleP95 -Force
    $report | Add-Member -NotePropertyName thresholds -NotePropertyValue ([pscustomobject]@{
        p99Ms = $LatencyP99LimitMs
        p95AboveIdleMs = $LatencyP95AboveIdleMs
    }) -Force
    $report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $resolvedOutput -Encoding utf8

    $window = [IkoreUiBenchmark.NativeWindow]::FindVisibleForProcess($process.Id)
    if ($window -ne [IntPtr]::Zero) {
        [void][IkoreUiBenchmark.NativeWindow]::RequestClose($window)
    }
    if (-not $process.WaitForExit(5000)) {
        throw 'O GPUI não concluiu o shutdown gracioso após o benchmark de latência.'
    }
    $report | ConvertTo-Json -Depth 8
    if ($EnforceThresholds -and -not $report.passed) {
        throw "Gate de latência reprovado: P95=$($report.p95Ms) ms (idle $idleP95 ms); P99=$($report.p99Ms) ms."
    }
}
finally {
    [IkoreUiBenchmark.NativeWindow]::StopWalk()
    if ($null -ne $process -and -not $process.HasExited) {
        Stop-Process -Id $process.Id -Force
        $process.WaitForExit()
    }
    foreach ($entry in @(
        @{ Name = 'IKORE_DATA_DIR'; Value = $previousDataDirectory },
        @{ Name = 'HVC_DATA_DIR'; Value = $previousDataDirectory },
        @{ Name = 'IKORE_BENCHMARK_UI_REPORT'; Value = $previousReport },
        @{ Name = 'HVC_BENCHMARK_UI_REPORT'; Value = $previousReport },
        @{ Name = 'IKORE_BENCHMARK_UI_SAMPLES'; Value = $previousSamples },
        @{ Name = 'HVC_BENCHMARK_UI_SAMPLES'; Value = $previousSamples },
        @{ Name = 'IKORE_BENCHMARK_UI_WARMUP'; Value = $previousWarmup },
        @{ Name = 'HVC_BENCHMARK_UI_WARMUP'; Value = $previousWarmup },
        @{ Name = 'IKORE_BENCHMARK_UI_SCENARIO'; Value = $previousScenario },
        @{ Name = 'HVC_BENCHMARK_UI_SCENARIO'; Value = $previousScenario },
        @{ Name = 'IKORE_VISUAL_QA_OFFER_PROFILES'; Value = $previousOffer },
        @{ Name = 'IKORE_VISUAL_QA_FAIL_SAVES'; Value = $previousFailSaves },
        @{ Name = 'IKORE_VISUAL_QA_PROFILE'; Value = $previousLook },
        @{ Name = 'IKORE_BENCHMARK_UI_WINDOW_SIZE'; Value = $previousWindowSize },
        @{ Name = 'HVC_BENCHMARK_UI_WINDOW_SIZE'; Value = $previousWindowSize }
    )) {
        if ($null -eq $entry.Value) {
            Remove-Item "Env:$($entry.Name)" -ErrorAction SilentlyContinue
        }
        else {
            Set-Item "Env:$($entry.Name)" $entry.Value
        }
    }
    $resolvedRuntimeRoot = (Resolve-Path -LiteralPath $runtimeRoot).Path
    $resolvedRuntimeDirectory = (Resolve-Path -LiteralPath $runtimeDirectory).Path
    if ($resolvedRuntimeDirectory.StartsWith(
        $resolvedRuntimeRoot + [System.IO.Path]::DirectorySeparatorChar,
        [System.StringComparison]::OrdinalIgnoreCase
    )) {
        Remove-Item -LiteralPath $resolvedRuntimeDirectory -Recurse -Force
    }
}
