param(
    [Parameter(Mandatory=$true)][ValidateSet(
        'sky-search','e7','sqlite',
        'paired-corpus-diagnosis','sky-ablations-real','sky-degraded-bm25',
        'sky-calibrate','sky-mutations','sky-scale','sky-scale-100','sky-scale-1000','sky-scale-10000',
        's15-5000','s15-50000'
    )][string]$Phase,
    [Parameter(Mandatory=$true)][string]$OutputDirectory,
    [ValidateSet('debug','release')][string]$Profile = 'release'
)
$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent $PSScriptRoot
$binaryName = if ($Phase -like 's15-*') { 'sky_s15.exe' } else { 'sky_baseline.exe' }
$binary = Join-Path $repository "target\$Profile\examples\$binaryName"
$directory = [IO.Directory]::CreateDirectory($OutputDirectory)
$outputFile = Join-Path $directory.FullName "$Phase.json"
$utf8 = [Text.UTF8Encoding]::new($false)
if (!(Test-Path -LiteralPath $binary)) { throw "Build the $Profile example before starting a phase." }

if (!('ParcelPower' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class ParcelPower {
    [StructLayout(LayoutKind.Sequential)]
    private struct Supply {
        public byte AC, Flag, Percent, Saver;
        public uint Seconds, Capacity;
    }
    [DllImport("kernel32.dll")] private static extern bool GetSystemPowerStatus(out Supply value);
    [DllImport("kernel32.dll")] private static extern uint SetThreadExecutionState(uint flags);
    public static bool OnAC() {
        Supply status;
        if (!GetSystemPowerStatus(out status)) throw new InvalidOperationException("Power status unavailable");
        return status.AC == 1;
    }
    public static void Awake(bool required) {
        if (SetThreadExecutionState(required ? 0x80000001u : 0x80000000u) == 0)
            throw new InvalidOperationException("Cannot set the Windows sleep request");
    }
}
"@
}

function Get-CompetingWork {
    Get-Process | Where-Object {
        $_.ProcessName -match '^(cargo|cargo-clippy|rustc|rustdoc|clippy-driver|rust-lld|MSBuild|cl|ninja|ctest|vstest.console)$' -or
        ($_.ProcessName -match '-[0-9a-f]{16}$' -and $_.Path -match '\\target\\(debug|release)\\deps\\')
    } | Select-Object -ExpandProperty ProcessName -Unique
}
function Get-SleepEvents([datetime]$begin, [datetime]$end) {
    foreach ($source in @(
        @{ ProviderName='Microsoft-Windows-Kernel-Power'; Id=@(42,107,506,507) },
        @{ ProviderName='Microsoft-Windows-Power-Troubleshooter'; Id=@(1) }
    )) {
        $source.LogName = 'System'
        $source.StartTime = $begin
        $source.EndTime = $end
        try {
            Get-WinEvent -FilterHashtable $source -ErrorAction Stop | ForEach-Object {
                [ordered]@{ provider=$_.ProviderName; id=$_.Id; time_utc=$_.TimeCreated.ToUniversalTime().ToString('o') }
            }
        } catch {
            if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound*') { throw }
        }
    }
}
function Get-DefenderStatus {
    try {
        $mp = Get-MpComputerStatus -ErrorAction Stop
        return [ordered]@{
            real_time_protection_enabled = [bool]$mp.RealTimeProtectionEnabled
            on_access_protection_enabled = [bool]$mp.OnAccessProtectionEnabled
            behavior_monitor_enabled = [bool]$mp.BehaviorMonitorEnabled
            antivirus_enabled = [bool]$mp.AntivirusEnabled
            am_service_enabled = [bool]$mp.AMServiceEnabled
            tamper_protected = [bool]$mp.IsTamperProtected
        }
    } catch {
        return [ordered]@{ error = 'Get-MpComputerStatus unavailable' }
    }
}
function Get-IsolatedTempRoot {
    $temp = [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\')
    $local = if ($env:LOCALAPPDATA) { [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'Temp')).TrimEnd('\') } else { '' }
    if ($local -and $temp -ieq $local) { return '%LOCALAPPDATA%\Temp\.tmp*' }
    return '%TEMP%\.tmp*'
}
function Save-Record([string]$name, $record) {
    [IO.File]::WriteAllText((Join-Path $directory.FullName $name), (ConvertTo-Json -InputObject $record -Depth 8), $utf8)
}

$mutex = [Threading.Mutex]::new($false,'Local\IkoreSkyLayerTwoMeasurements')
$owned = $false
$guard = $false
try {
    try { $owned = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $owned = $true }
    if (!$owned) { throw 'Another Sky phase is running.' }
    [ParcelPower]::Awake($true)
    $guard = $true
    $commit = (git -C $repository rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Unable to record the measured revision.' }
    $rejected = @()
    do {
        $startAC = [ParcelPower]::OnAC()
        if (!$startAC) { throw 'Connect AC power before measuring.' }
        $competition = @(Get-CompetingWork)
        if ($competition.Count) { throw "Wait for competing build or test processes: $competition" }
        $begin = Get-Date
        $warmup = $null
        if ($Phase -match '^(retrieval|scale-|sky-scale|sky-ablations-real|sky-calibrate|s15-|pulsations|live|e7)') {
            $model = 'nomic-embed-text:137m-v1.5-fp16'
            $request = @{ model=$model; input='search_query: parcel clearinghouse warmup'; keep_alive='10m'; truncate=$false }
            $response = Invoke-RestMethod -Method Post -Uri 'http://127.0.0.1:11434/api/embed' -ContentType 'application/json' -Body ($request | ConvertTo-Json) -TimeoutSec 120
            if ($response.embeddings.Count -ne 1 -or $response.embeddings[0].Count -ne 768) { throw 'Invalid warmup embedding.' }
            $warmup = [ordered]@{ model=$model; discarded=$true; dimensions=768; warmup_keep_alive='10m'; measured_keep_alive='Ollama server default (legacy omits keep_alive)' }
            if ($Phase -eq 'e7') { $warmup.measured_keep_alive = '10m; explicit unload with 0 for cold trials' }
            $models = (Invoke-RestMethod -Uri 'http://127.0.0.1:11434/api/ps').models
            $loaded = $models | Where-Object { $_.name -eq $model } | Select-Object -First 1
            $warmup.warmup_expires_at = [string]$loaded.expires_at
        }
        $stageFile = Join-Path $directory.FullName "$Phase-attempt.json"
        $child = New-Object Diagnostics.Process
        $child.StartInfo.FileName = $binary
        $child.StartInfo.Arguments = "$Phase ""$stageFile"""
        $child.StartInfo.WorkingDirectory = $repository
        $child.StartInfo.UseShellExecute = $false
        $child.StartInfo.CreateNoWindow = $true
        $child.StartInfo.RedirectStandardError = $true
        $child.StartInfo.EnvironmentVariables['IKORE_SKY_PROGRESS_FILE'] = Join-Path $directory.FullName "$Phase-progress.json"
        $peak = 0L
        $wentOffline = $false
        $interrupted = $false
        $nextCheck = [datetime]::MinValue
        try {
            [void]$child.Start()
            $diagnostics = $child.StandardError.ReadToEndAsync()
            do {
                $child.Refresh()
                if (!$child.HasExited) { $peak = [Math]::Max($peak, $child.PeakWorkingSet64) }
                if ((Get-Date) -ge $nextCheck) {
                    $wentOffline = $wentOffline -or ![ParcelPower]::OnAC()
                    $competition = @(($competition + @(Get-CompetingWork)) | Sort-Object -Unique)
                    if (($wentOffline -or $competition.Count) -and !$child.HasExited) {
                        $interrupted = $true
                        $child.Kill()
                        $child.WaitForExit()
                        break
                    }
                    $nextCheck = (Get-Date).AddSeconds(2)
                }
            } until ($child.WaitForExit(25))
            $log = $diagnostics.GetAwaiter().GetResult()
            [IO.File]::WriteAllText((Join-Path $directory.FullName "$Phase.log"), $log, $utf8)
            $exitCode = $child.ExitCode
            if ($exitCode -ne 0 -and !$interrupted) { throw "$Phase exited with code $exitCode. $log" }
        } finally {
            $child.Dispose()
        }
        $end = Get-Date
        $events = @(Get-SleepEvents $begin $end)
        $endAC = [ParcelPower]::OnAC()
        $defender = Get-DefenderStatus
        $tempRoot = Get-IsolatedTempRoot
        $record = [ordered]@{ phase=$Phase; cargo_profile=$Profile; ikore_commit=$commit; start_utc=$begin.ToUniversalTime().ToString('o'); end_utc=$end.ToUniversalTime().ToString('o'); ac_start=$startAC; ac_end=$endAC; ac_continuous=(!$wentOffline -and $endAC); system_sleep_inhibited=$true; sleep_resume_events=$events; competing_processes=$competition; defender=$defender; isolated_temp_root=$tempRoot; ollama=$warmup; peak_working_set_bytes=$peak; exit_code=$exitCode }
        $invalid = ($events.Count -gt 0 -or !$record.ac_continuous -or $competition.Count -gt 0)
        if ($invalid) {
            $rejected += $record
            Save-Record "$Phase-rejected.json" $rejected
            Write-Output "Discarded interrupted $Phase attempt."
        }
    } while ($invalid)
    [IO.File]::Copy($stageFile,$outputFile,$true)
    [IO.File]::Delete($stageFile)
    Save-Record "$Phase-memory.json" $record
} finally {
    if ($guard) { [ParcelPower]::Awake($false) }
    if ($owned) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
}
