param(
    [Parameter(Mandatory = $true)][string]$Label,
    [Parameter(Mandatory = $true)][string]$RawJsonlPath,
    [Parameter(Mandatory = $true)][string]$SummaryJsonPath,
    [string]$LegacyWorktree = 'C:\Users\natha\Documents\Nathan\Ichor\IkoreLegacyBench',
    [string]$SkyConfigPath = '',
    [int]$Scale = 0,
    [int]$Rounds = 5,
    [int]$WarmupCount = 12,
    [int]$QuestionLimit = 0,
    [switch]$SkipPowerChecks
)
$ErrorActionPreference = 'Stop'

$repository = Split-Path -Parent $PSScriptRoot
$skyBin = Join-Path $repository 'target\release\examples\sky_baseline.exe'
$legacyBin = Join-Path $LegacyWorktree 'target\release\examples\sky_baseline.exe'
$utf8 = [Text.UTF8Encoding]::new($false)
[Console]::InputEncoding = $utf8
[Console]::OutputEncoding = $utf8
$expectedManifest = '7ccba89affa6cf5a5e8d3c7e6985c88e710c0b2c413a37b15bb5b0c2682f35ca'
$expectedDigest = '0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f'
$pinnedModel = 'nomic-embed-text:137m-v1.5-fp16'

if (!(Test-Path -LiteralPath $skyBin)) { throw "Missing release Sky binary: $skyBin" }
if (!(Test-Path -LiteralPath $legacyBin)) { throw "Missing release Legacy binary: $legacyBin" }

if (!('SkyL5Helpers' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class SkyL5Helpers {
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
            throw new InvalidOperationException("Cannot set Windows sleep request");
    }

    public static double Percentile(double[] values, int p) {
        if (values == null || values.Length == 0) return double.NaN;
        var sorted = (double[])values.Clone();
        Array.Sort(sorted);
        int idx = (sorted.Length * p + 99) / 100 - 1;
        if (idx < 0) idx = 0;
        if (idx >= sorted.Length) idx = sorted.Length - 1;
        return sorted[idx];
    }

    // Paired bootstrap over per-question values: returns [mean_a, mean_b, mean_diff, ci95_low, ci95_high].
    public static double[] PairedBootstrap(double[] a, double[] b, int resamples, int seed) {
        int n = a.Length;
        if (n == 0 || b.Length != n) return new double[] { double.NaN, double.NaN, double.NaN, double.NaN, double.NaN };
        double sumA = 0.0, sumB = 0.0;
        double[] diffs = new double[n];
        for (int i = 0; i < n; i++) {
            sumA += a[i];
            sumB += b[i];
            diffs[i] = a[i] - b[i];
        }
        double meanA = sumA / n;
        double meanB = sumB / n;
        double meanDiff = meanA - meanB;
        var rng = new Random(seed);
        var boot = new double[resamples];
        for (int r = 0; r < resamples; r++) {
            double s = 0.0;
            for (int i = 0; i < n; i++) {
                s += diffs[rng.Next(n)];
            }
            boot[r] = s / n;
        }
        Array.Sort(boot);
        int lo = (int)Math.Floor(0.025 * (resamples - 1));
        int hi = (int)Math.Ceiling(0.975 * (resamples - 1));
        return new double[] { meanA, meanB, meanDiff, boot[lo], boot[hi] };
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
    $out = @()
    foreach ($source in @(
        @{ ProviderName = 'Microsoft-Windows-Kernel-Power'; Id = @(42, 107, 506, 507) },
        @{ ProviderName = 'Microsoft-Windows-Power-Troubleshooter'; Id = @(1) }
    )) {
        $source.LogName = 'System'
        $source.StartTime = $begin
        $source.EndTime = $end
        try {
            $out += Get-WinEvent -FilterHashtable $source -ErrorAction Stop | ForEach-Object {
                [ordered]@{ provider = $_.ProviderName; id = $_.Id; time_utc = $_.TimeCreated.ToUniversalTime().ToString('o') }
            }
        } catch {
            if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound*') { throw }
        }
    }
    return $out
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

function Resolve-AbsPath([string]$p) {
    if ([IO.Path]::IsPathRooted($p)) { return $p }
    return (Join-Path $repository $p)
}

function Summarize-Metric([double[]]$xs) {
    if (!$xs -or $xs.Count -eq 0) {
        return [ordered]@{ n = 0; mean = $null; p50 = $null; p95 = $null }
    }
    $sum = 0.0
    foreach ($x in $xs) { $sum += $x }
    return [ordered]@{
        n = $xs.Count
        mean = [Math]::Round($sum / $xs.Count, 6)
        p50 = [Math]::Round([SkyL5Helpers]::Percentile($xs, 50), 6)
        p95 = [Math]::Round([SkyL5Helpers]::Percentile($xs, 95), 6)
    }
}

function Compute-ConditionSummary($records, [bool]$useSearchOnly) {
    $metricKeys = @(
        'recall_5', 'recall_10', 'recall_all', 'mrr', 'ndcg_10',
        'context_precision', 'tokens', 'tokens_per_hit',
        'file_hit', 'line_hit', 'correct_refusal', 'unanswered_tokens',
        'max_delivered_similarity', 'in_process_latency_ms', 'driver_latency_ms'
    )
    $out = [ordered]@{ samples = $records.Count }
    $byStrategy = @{}
    $byFallback = @{}
    foreach ($rec in $records) {
        $st = [string]$rec.strategy
        if (!$byStrategy.ContainsKey($st)) { $byStrategy[$st] = 0 }
        $byStrategy[$st]++
        if ($rec.PSObject.Properties['fallback_reason'] -and $null -ne $rec.fallback_reason) {
            $fb = [string]$rec.fallback_reason
            if (!$byFallback.ContainsKey($fb)) { $byFallback[$fb] = 0 }
            $byFallback[$fb]++
        }
    }
    $out.by_strategy = $byStrategy
    $out.fallback_reasons = $byFallback

    $metricsOut = [ordered]@{}
    foreach ($key in $metricKeys) {
        $vals = [System.Collections.Generic.List[double]]::new()
        foreach ($rec in $records) {
            $m = if ($useSearchOnly) { $rec.search_only.metrics } else { $rec.metrics }
            if ($key -eq 'in_process_latency_ms') {
                $vals.Add([double]$rec.in_process_latency_ms)
            } elseif ($key -eq 'driver_latency_ms') {
                $vals.Add([double]$rec.driver_latency_ms)
            } else {
                if ($key -eq 'max_delivered_similarity' -and $rec.category -ne 'unanswered') { continue }
                $raw = $m.$key
                if ($null -eq $raw) { continue }
                if ($raw -is [bool]) {
                    $vals.Add($(if ($raw) { 1.0 } else { 0.0 }))
                } else {
                    $vals.Add([double]$raw)
                }
            }
        }
        $metricsOut[$key] = Summarize-Metric $vals.ToArray()
    }
    $out.metrics = $metricsOut

    $byCat = [ordered]@{}
    foreach ($group in ($records | Group-Object category | Sort-Object Name)) {
        $catMetrics = [ordered]@{ samples = $group.Count }
        foreach ($key in @('recall_10', 'recall_all', 'context_precision', 'tokens_per_hit', 'file_hit', 'line_hit', 'correct_refusal', 'unanswered_tokens', 'in_process_latency_ms')) {
            $vals = [System.Collections.Generic.List[double]]::new()
            foreach ($rec in $group.Group) {
                $m = if ($useSearchOnly) { $rec.search_only.metrics } else { $rec.metrics }
                if ($key -eq 'in_process_latency_ms') {
                    $vals.Add([double]$rec.in_process_latency_ms)
                } else {
                    $raw = $m.$key
                    if ($null -eq $raw) { continue }
                    if ($raw -is [bool]) { $vals.Add($(if ($raw) { 1.0 } else { 0.0 })) } else { $vals.Add([double]$raw) }
                }
            }
            $catMetrics[$key] = Summarize-Metric $vals.ToArray()
        }
        $byCat[$group.Name] = $catMetrics
    }
    $out.by_category = $byCat
    return $out
}

function PerQuestion-MeanMap($records, [string]$key, [bool]$useSearchOnly) {
    $map = @{}
    foreach ($group in ($records | Group-Object question)) {
        $vals = [System.Collections.Generic.List[double]]::new()
        foreach ($rec in $group.Group) {
            $m = if ($useSearchOnly) { $rec.search_only.metrics } else { $rec.metrics }
            $raw = if ($key -eq 'in_process_latency_ms') { $rec.in_process_latency_ms } else { $m.$key }
            if ($null -eq $raw) { continue }
            if ($raw -is [bool]) { $vals.Add($(if ($raw) { 1.0 } else { 0.0 })) } else { $vals.Add([double]$raw) }
        }
        if ($vals.Count -gt 0) {
            $sum = 0.0
            foreach ($v in $vals) { $sum += $v }
            $map[$group.Name] = $sum / $vals.Count
        }
    }
    return $map
}

function Run-PairedBootstrap($recordsA, [bool]$useSearchOnlyA, $recordsB, [string]$key, [bool]$lowerIsBetter, [int]$resamples, [int]$seed) {
    $mapA = PerQuestion-MeanMap $recordsA $key $useSearchOnlyA
    $mapB = PerQuestion-MeanMap $recordsB $key $false
    $common = @($mapA.Keys | Where-Object { $mapB.ContainsKey($_) } | Sort-Object)
    if ($common.Count -eq 0) {
        return [ordered]@{ n_questions = 0; pass = $null }
    }
    $arrA = New-Object double[] $common.Count
    $arrB = New-Object double[] $common.Count
    for ($i = 0; $i -lt $common.Count; $i++) {
        $arrA[$i] = [double]$mapA[$common[$i]]
        $arrB[$i] = [double]$mapB[$common[$i]]
    }
    $res = [SkyL5Helpers]::PairedBootstrap($arrA, $arrB, $resamples, $seed)
    $meanA = $res[0]; $meanB = $res[1]; $diff = $res[2]; $lo = $res[3]; $hi = $res[4]
    $ciContainsZero = ($lo -le 0.0 -and $hi -ge 0.0)
    $pass = if ($lowerIsBetter) { ($diff -le 0.0) -or $ciContainsZero } else { ($diff -ge 0.0) -or $ciContainsZero }
    return [ordered]@{
        n_questions = $common.Count
        resamples = $resamples
        seed = $seed
        sky_mean = [Math]::Round($meanA, 6)
        legacy_mean = [Math]::Round($meanB, 6)
        mean_diff = [Math]::Round($diff, 6)
        ci95_low = [Math]::Round($lo, 6)
        ci95_high = [Math]::Round($hi, 6)
        ci95_contains_zero = $ciContainsZero
        lower_is_better = $lowerIsBetter
        pass = $pass
    }
}

$rawAbs = Resolve-AbsPath $RawJsonlPath
$summaryAbs = Resolve-AbsPath $SummaryJsonPath
[void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($rawAbs))
[void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($summaryAbs))

$mutex = [Threading.Mutex]::new($false, 'Local\IkoreSkyLayerFiveMeasurements')
$owned = $false
$guard = $false
$skyProc = $null
$legacyProc = $null

try {
    try { $owned = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $owned = $true }
    if (!$owned) { throw 'Another Sky Layer 5 measurement is running.' }

    [SkyL5Helpers]::Awake($true)
    $guard = $true

    $startAC = [SkyL5Helpers]::OnAC()
    if (!$SkipPowerChecks -and !$startAC) { throw 'Connect AC power before measuring.' }
    $competition = @(Get-CompetingWork)
    if (!$SkipPowerChecks -and $competition.Count -gt 0) { throw "Competing build/test processes active: $($competition -join ', ')" }

    # Verify identical frozen corpus MANIFEST.sha256 in both repos.
    $skyManifest = (Get-FileHash -Algorithm SHA256 (Join-Path $repository 'crates\ikore-test-support\fixtures\sky-bench\MANIFEST.sha256')).Hash.ToLower()
    $legManifest = (Get-FileHash -Algorithm SHA256 (Join-Path $LegacyWorktree 'crates\ikore-test-support\fixtures\sky-bench\MANIFEST.sha256')).Hash.ToLower()
    if ($skyManifest -ne $expectedManifest -or $legManifest -ne $expectedManifest) {
        throw "MANIFEST.sha256 mismatch: sky=$skyManifest legacy=$legManifest expected=$expectedManifest"
    }

    # Verify Ollama pinned tag & digest, and perform warmup embedding.
    $tags = Invoke-RestMethod -Uri 'http://127.0.0.1:11434/api/tags' -TimeoutSec 30
    $modelEntry = $tags.models | Where-Object { $_.name -eq $pinnedModel -or $_.model -eq $pinnedModel } | Select-Object -First 1
    if (!$modelEntry) { throw "Pinned Ollama model $pinnedModel not found." }
    $observedDigest = ([string]$modelEntry.digest).Replace('sha256:', '')
    if ($observedDigest -ne $expectedDigest) {
        throw "Ollama digest mismatch: observed=$observedDigest expected=$expectedDigest"
    }
    $warmReq = @{ model = $pinnedModel; input = 'search_query: parcel clearinghouse layer 5 warmup'; keep_alive = '30m'; truncate = $false }
    $warmResp = Invoke-RestMethod -Method Post -Uri 'http://127.0.0.1:11434/api/embed' -ContentType 'application/json' -Body ($warmReq | ConvertTo-Json) -TimeoutSec 120
    if ($warmResp.embeddings.Count -ne 1 -or $warmResp.embeddings[0].Count -ne 768) {
        throw 'Invalid Ollama warmup embedding response.'
    }

    $skyCommit = (git -C $repository rev-parse HEAD).Trim()
    $legacyCommit = (git -C $LegacyWorktree rev-parse HEAD).Trim()

    # Build question list.
    if ($Scale -gt 0) {
        $questionIds = @('L0', "L$([int][Math]::Floor($Scale / 2))", "L$($Scale - 1)")
    } else {
        $qs = Get-Content -LiteralPath (Join-Path $repository 'crates\ikore-test-support\fixtures\sky-bench\questions.yaml') -Raw | ConvertFrom-Json
        $questionIds = @($qs | ForEach-Object { [string]$_.id })
        if ($QuestionLimit -gt 0 -and $QuestionLimit -lt $questionIds.Count) {
            $questionIds = @($questionIds | Select-Object -First $QuestionLimit)
        }
    }
    $effectiveWarmup = [Math]::Min($WarmupCount, $questionIds.Count)

    $begin = Get-Date
    $wentOffline = $false

    # Spawn Sky server.
    $skyArgs = 'sky-serve'
    if ($SkyConfigPath -ne '') { $skyArgs += " --config `"$(Resolve-AbsPath $SkyConfigPath)`"" }
    if ($Scale -gt 0) { $skyArgs += " --scale $Scale" }
    $skyProc = New-Object Diagnostics.Process
    $skyProc.StartInfo.FileName = $skyBin
    $skyProc.StartInfo.Arguments = $skyArgs
    $skyProc.StartInfo.WorkingDirectory = $repository
    $skyProc.StartInfo.UseShellExecute = $false
    $skyProc.StartInfo.CreateNoWindow = $true
    $skyProc.StartInfo.RedirectStandardInput = $true
    $skyProc.StartInfo.RedirectStandardOutput = $true
    $skyProc.StartInfo.RedirectStandardError = $true
    [void]$skyProc.Start()
    $skyErrTask = $skyProc.StandardError.ReadToEndAsync()

    # Spawn Legacy server.
    $legArgs = 'serve'
    if ($Scale -gt 0) { $legArgs += " --scale $Scale" }
    $legacyProc = New-Object Diagnostics.Process
    $legacyProc.StartInfo.FileName = $legacyBin
    $legacyProc.StartInfo.Arguments = $legArgs
    $legacyProc.StartInfo.WorkingDirectory = $LegacyWorktree
    $legacyProc.StartInfo.UseShellExecute = $false
    $legacyProc.StartInfo.CreateNoWindow = $true
    $legacyProc.StartInfo.RedirectStandardInput = $true
    $legacyProc.StartInfo.RedirectStandardOutput = $true
    $legacyProc.StartInfo.RedirectStandardError = $true
    [void]$legacyProc.Start()
    $legErrTask = $legacyProc.StandardError.ReadToEndAsync()

    $skyIn = [IO.StreamWriter]::new($skyProc.StandardInput.BaseStream, $utf8)
    $legIn = [IO.StreamWriter]::new($legacyProc.StandardInput.BaseStream, $utf8)

    $skyReadyRaw = $skyProc.StandardOutput.ReadLine()
    if ([string]::IsNullOrWhiteSpace($skyReadyRaw)) {
        $skyProc.WaitForExit(5000) | Out-Null
        throw "Sky server failed to start. stderr: $($skyErrTask.GetAwaiter().GetResult())"
    }
    $skyReady = $skyReadyRaw | ConvertFrom-Json
    if (!$skyReady.ready) { throw "Sky server did not signal ready: $skyReadyRaw" }

    $legReadyRaw = $legacyProc.StandardOutput.ReadLine()
    if ([string]::IsNullOrWhiteSpace($legReadyRaw)) {
        $legacyProc.WaitForExit(5000) | Out-Null
        throw "Legacy server failed to start. stderr: $($legErrTask.GetAwaiter().GetResult())"
    }
    $legReady = $legReadyRaw | ConvertFrom-Json
    if (!$legReady.ready) { throw "Legacy server did not signal ready: $legReadyRaw" }

    Write-Output "Servers ready (Sky index=$([Math]::Round($skyReady.index_ms, 1)) ms, Legacy index=$([Math]::Round($legReady.index_ms, 1)) ms). Warmup=$effectiveWarmup, Questions=$($questionIds.Count), Rounds=$Rounds."

    $skyPeak = 0L
    $legPeak = 0L
    $conditionsBase = @('legacy_shadow', 'legacy_off', 'sky_a', 'sky_b')

    function Invoke-OneSample([string]$qid, [string]$cond) {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        if ($cond -eq 'legacy_shadow' -or $cond -eq 'legacy_off') {
            $wireCond = if ($cond -eq 'legacy_shadow') { 'shadow' } else { 'off' }
            $payload = (@{ question = $qid; condition = $wireCond } | ConvertTo-Json -Compress)
            $legIn.WriteLine($payload)
            $legIn.Flush()
            $respRaw = $legacyProc.StandardOutput.ReadLine()
            $sw.Stop()
            if ([string]::IsNullOrWhiteSpace($respRaw)) {
                throw "Legacy server closed unexpectedly on $qid ($cond). stderr: $($legErrTask.GetAwaiter().GetResult())"
            }
        } else {
            $payload = (@{ question = $qid; condition = $cond } | ConvertTo-Json -Compress)
            $skyIn.WriteLine($payload)
            $skyIn.Flush()
            $respRaw = $skyProc.StandardOutput.ReadLine()
            $sw.Stop()
            if ([string]::IsNullOrWhiteSpace($respRaw)) {
                throw "Sky server closed unexpectedly on $qid ($cond). stderr: $($skyErrTask.GetAwaiter().GetResult())"
            }
        }
        $obj = $respRaw | ConvertFrom-Json
        if ($obj.question -ne $qid) { throw "Response question mismatch: expected $qid got $($obj.question)" }
        if (($cond -eq 'sky_a' -or $cond -eq 'sky_b') -and $null -ne $obj.degraded) {
            throw "Sky degraded on $qid ($cond): $($obj.degraded)"
        }
        return [ordered]@{
            obj = $obj
            driver_latency_ms = [Math]::Round($sw.Elapsed.TotalMilliseconds, 4)
        }
    }

    # Discarded warmup.
    for ($w = 0; $w -lt $effectiveWarmup; $w++) {
        $qid = $questionIds[$w]
        foreach ($c in $conditionsBase) {
            [void](Invoke-OneSample $qid $c)
        }
    }
    Write-Output "Warmup completed ($effectiveWarmup questions x 4 conditions discarded)."

    $allRecords = [System.Collections.Generic.List[object]]::new()
    $writer = [IO.StreamWriter]::new($rawAbs, $false, $utf8)
    try {
        for ($round = 1; $round -le $Rounds; $round++) {
            # Deterministic shuffle with seed = round number (5-Q4).
            $shuffled = @($questionIds)
            $rng = [System.Random]::new($round)
            for ($i = $shuffled.Count - 1; $i -gt 0; $i--) {
                $j = $rng.Next($i + 1)
                $tmp = $shuffled[$i]
                $shuffled[$i] = $shuffled[$j]
                $shuffled[$j] = $tmp
            }

            for ($qIdx = 0; $qIdx -lt $shuffled.Count; $qIdx++) {
                $qid = $shuffled[$qIdx]
                $offset = ($qIdx + $round - 1) % 4
                for ($slot = 0; $slot -lt 4; $slot++) {
                    $cond = $conditionsBase[($offset + $slot) % 4]
                    $sample = Invoke-OneSample $qid $cond
                    $rec = [ordered]@{
                        round = $round
                        order_in_round = $qIdx + 1
                        latin_slot = $slot
                        condition = $cond
                        question = $sample.obj.question
                        category = $sample.obj.category
                        feature = $sample.obj.feature
                        stage = $sample.obj.stage
                        names_feature = $sample.obj.names_feature
                        strategy = $sample.obj.strategy
                        in_process_latency_ms = $sample.obj.in_process_latency_ms
                        driver_latency_ms = $sample.driver_latency_ms
                        facts_in_order = $sample.obj.facts_in_order
                        metrics = $sample.obj.metrics
                    }
                    if ($cond -eq 'sky_a' -or $cond -eq 'sky_b') {
                        $rec.embed_ms = $sample.obj.embed_ms
                        $rec.package_star_count = $sample.obj.package_star_count
                        $rec.search_star_count = $sample.obj.search_star_count
                        $rec.degraded = $sample.obj.degraded
                        if ($cond -eq 'sky_a') { $rec.search_only = $sample.obj.search_only }
                    } else {
                        $rec.fallback_reason = $sample.obj.fallback_reason
                        $rec.query_gateway = $sample.obj.query_gateway
                    }
                    $jsonLine = ($rec | ConvertTo-Json -Depth 12 -Compress)
                    $writer.WriteLine($jsonLine)
                    $allRecords.Add([PSCustomObject]$rec)
                }

                if ((($qIdx + 1) % 12) -eq 0) {
                    if (!$SkipPowerChecks -and ![SkyL5Helpers]::OnAC()) { $wentOffline = $true }
                    $compNow = @(Get-CompetingWork)
                    if ($compNow.Count -gt 0) { $competition = @(($competition + $compNow) | Sort-Object -Unique) }
                    $skyProc.Refresh(); $legacyProc.Refresh()
                    if (!$skyProc.HasExited) { $skyPeak = [Math]::Max($skyPeak, $skyProc.PeakWorkingSet64) }
                    if (!$legacyProc.HasExited) { $legPeak = [Math]::Max($legPeak, $legacyProc.PeakWorkingSet64) }
                }
            }
            $writer.Flush()
            Write-Output "Completed round $round/$Rounds ($($allRecords.Count) total samples)."
        }
    } finally {
        $writer.Dispose()
    }

    # Final peak working set + clean shutdown.
    $skyProc.Refresh(); $legacyProc.Refresh()
    if (!$skyProc.HasExited) { $skyPeak = [Math]::Max($skyPeak, $skyProc.PeakWorkingSet64) }
    if (!$legacyProc.HasExited) { $legPeak = [Math]::Max($legPeak, $legacyProc.PeakWorkingSet64) }
    $skyIn.WriteLine('{"command":"quit"}'); $skyIn.Flush()
    $legIn.WriteLine('{"command":"quit"}'); $legIn.Flush()
    [void]$skyProc.WaitForExit(30000)
    [void]$legacyProc.WaitForExit(30000)

    $end = Get-Date
    $endAC = [SkyL5Helpers]::OnAC()
    $sleepEvents = @(Get-SleepEvents $begin $end)
    $defender = Get-DefenderStatus
    $cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1)
    $os = (Get-CimInstance Win32_OperatingSystem)

    # Check cross-round variation of Sky facts (5-Q4).
    $skyVariations = @()
    foreach ($c in @('sky_a', 'sky_b')) {
        $cRecs = @($allRecords | Where-Object { $_.condition -eq $c })
        foreach ($grp in ($cRecs | Group-Object question)) {
            $signatures = @($grp.Group | ForEach-Object { ($_.facts_in_order -join ',') } | Select-Object -Unique)
            if ($signatures.Count -gt 1) {
                $skyVariations += [ordered]@{ condition = $c; question = $grp.Name; distinct_orders = $signatures.Count }
            }
        }
    }

    $recLegShadow = @($allRecords | Where-Object { $_.condition -eq 'legacy_shadow' })
    $recLegOff = @($allRecords | Where-Object { $_.condition -eq 'legacy_off' })
    $recSkyA = @($allRecords | Where-Object { $_.condition -eq 'sky_a' })
    $recSkyB = @($allRecords | Where-Object { $_.condition -eq 'sky_b' })

    $condSummaries = [ordered]@{
        legacy_shadow = Compute-ConditionSummary $recLegShadow $false
        legacy_off = Compute-ConditionSummary $recLegOff $false
        sky_a = Compute-ConditionSummary $recSkyA $false
        sky_a_search_only = Compute-ConditionSummary $recSkyA $true
        sky_b = Compute-ConditionSummary $recSkyB $false
    }

    # Formal 5-Q5 paired bootstrap (10,000 resamples, seed 5, 95% CI).
    $bootstrap = [ordered]@{}
    $acceptance = [ordered]@{}
    if ($Scale -eq 0) {
        $qualitySpecs = @(
            @{ key = 'recall_10'; lower = $false },
            @{ key = 'recall_all'; lower = $false },
            @{ key = 'context_precision'; lower = $false },
            @{ key = 'tokens_per_hit'; lower = $true }
        )
        $allQualityPass = $true
        foreach ($spec in $qualitySpecs) {
            $k = $spec.key
            $lower = $spec.lower
            $vsShadow = Run-PairedBootstrap $recSkyA $false $recLegShadow $k $lower 10000 5
            $vsOff = Run-PairedBootstrap $recSkyA $false $recLegOff $k $lower 10000 5
            $bestLegacyCond = if ($lower) {
                if ($vsOff.legacy_mean -le $vsShadow.legacy_mean) { 'legacy_off' } else { 'legacy_shadow' }
            } else {
                if ($vsOff.legacy_mean -ge $vsShadow.legacy_mean) { 'legacy_off' } else { 'legacy_shadow' }
            }
            $bestCmp = if ($bestLegacyCond -eq 'legacy_off') { $vsOff } else { $vsShadow }
            $bootstrap[$k] = [ordered]@{
                best_legacy_condition = $bestLegacyCond
                sky_a_vs_best_legacy = $bestCmp
                sky_a_vs_legacy_shadow = $vsShadow
                sky_a_vs_legacy_off = $vsOff
                sky_a_search_only_vs_legacy_off = Run-PairedBootstrap $recSkyA $true $recLegOff $k $lower 10000 5
                sky_b_vs_legacy_off = Run-PairedBootstrap $recSkyB $false $recLegOff $k $lower 10000 5
            }
            if (!$bestCmp.pass) { $allQualityPass = $false }
        }
        $skyP50 = $condSummaries.sky_a.metrics.in_process_latency_ms.p50
        $skyP95 = $condSummaries.sky_a.metrics.in_process_latency_ms.p95
        $shP50 = $condSummaries.legacy_shadow.metrics.in_process_latency_ms.p50
        $shP95 = $condSummaries.legacy_shadow.metrics.in_process_latency_ms.p95
        $offP50 = $condSummaries.legacy_off.metrics.in_process_latency_ms.p50
        $offP95 = $condSummaries.legacy_off.metrics.in_process_latency_ms.p95
        $latP50Pass = ($skyP50 -le $shP50)
        $latP95Pass = ($skyP95 -le $shP95)
        $acceptance = [ordered]@{
            quality_all_pass = $allQualityPass
            latency_p50_vs_shadow_pass = $latP50Pass
            latency_p95_vs_shadow_pass = $latP95Pass
            latency_vs_shadow = [ordered]@{ sky_a_p50 = $skyP50; legacy_shadow_p50 = $shP50; sky_a_p95 = $skyP95; legacy_shadow_p95 = $shP95 }
            latency_vs_off = [ordered]@{ sky_a_p50 = $skyP50; legacy_off_p50 = $offP50; sky_a_p95 = $skyP95; legacy_off_p95 = $offP95 }
            overall_5_q5_pass = ($allQualityPass -and $latP50Pass -and $latP95Pass)
        }
    }

    $validWindow = ($sleepEvents.Count -eq 0 -and !$wentOffline -and $endAC -and $competition.Count -eq 0)
    $summary = [ordered]@{
        label = $Label
        protocol = '5-Q4'
        acceptance_rule = '5-Q5'
        manifest_sha256 = $expectedManifest
        ikore_commit = $skyCommit
        legacy_commit = $legacyCommit
        sky_config_path = if ($SkyConfigPath -ne '') { $SkyConfigPath } else { 'default_provisional' }
        scale_notes = $Scale
        rounds = $Rounds
        warmup_questions = $effectiveWarmup
        measured_questions = $questionIds.Count
        total_samples = $allRecords.Count
        raw_jsonl = $RawJsonlPath
        window_valid = $validWindow
        machine = [ordered]@{
            start_utc = $begin.ToUniversalTime().ToString('o')
            end_utc = $end.ToUniversalTime().ToString('o')
            elapsed_seconds = [Math]::Round(($end - $begin).TotalSeconds, 2)
            ac_start = $startAC
            ac_end = $endAC
            ac_continuous = (!$wentOffline -and $endAC)
            system_sleep_inhibited = $true
            sleep_resume_events = $sleepEvents
            competing_processes = $competition
            defender = $defender
            cpu_name = $cpu.Name
            cpu_cores = $cpu.NumberOfCores
            cpu_logical = $cpu.NumberOfLogicalProcessors
            ram_gb = [Math]::Round($os.TotalVisibleMemorySize / 1MB, 2)
            os_caption = $os.Caption
            os_build = $os.BuildNumber
            ollama_model = $pinnedModel
            ollama_digest = $observedDigest
        }
        servers = [ordered]@{
            sky = [ordered]@{
                index_ms = $skyReady.index_ms
                db_bytes = $skyReady.db_bytes
                stars = $skyReady.stars
                peak_working_set_bytes = $skyPeak
                exit_code = $skyProc.ExitCode
            }
            legacy = [ordered]@{
                index_ms = $legReady.index_ms
                db_bytes = $legReady.db_bytes
                indexed_notes = $legReady.indexed_notes
                index_problem = $legReady.index_problem
                peak_working_set_bytes = $legPeak
                exit_code = $legacyProc.ExitCode
            }
        }
        sky_cross_round_variation_count = $skyVariations.Count
        sky_cross_round_variations = $skyVariations
        conditions = $condSummaries
        bootstrap_5_q5 = $bootstrap
        acceptance_5_q5 = $acceptance
    }

    [IO.File]::WriteAllText($summaryAbs, (ConvertTo-Json -InputObject $summary -Depth 12), $utf8)
    Write-Output "Saved paired summary to $summaryAbs (window_valid=$validWindow, sky_variations=$($skyVariations.Count))."
    if (!$SkipPowerChecks -and !$validWindow) {
        throw 'Measurement window was invalidated by power, sleep, or competing work!'
    }
} finally {
    if ($skyProc -and !$skyProc.HasExited) { try { $skyProc.Kill() } catch {} }
    if ($legacyProc -and !$legacyProc.HasExited) { try { $legacyProc.Kill() } catch {} }
    if ($skyProc) { $skyProc.Dispose() }
    if ($legacyProc) { $legacyProc.Dispose() }
    if ($guard) { [SkyL5Helpers]::Awake($false) }
    if ($owned) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
}
