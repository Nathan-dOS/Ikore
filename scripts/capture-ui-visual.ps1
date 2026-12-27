<#
.SYNOPSIS
Captures deterministic offline GPUI screenshots of Ikore across themes, motion modes, and window sizes.

.DESCRIPTION
Feature 28 Layer 4 visual QA driver (`01-4A` §5, `F28-C4-D01`).
Launches `ikore.exe` against a disposable `IKORE_DATA_DIR`, drives env-gated offline scenarios
without touching production data or external LLM providers, waits for the GPUI ready handshake,
captures the real rendered window via Win32 `PrintWindow(..., PW_RENDERFULLCONTENT)`, validates
that the captured PNG is non-blank, and writes a manifest JSON next to the images.
#>
[CmdletBinding()]
param(
    [string]$BinaryPath = '',
    [string]$Sublayer = '4A',
    [string[]]$Scenarios = @('4a-shell', '4a-learning', '4a-palette', '4a-collapsed'),
    [string[]]$WindowSizes = @('1440x900', '1280x800'),
    [ValidateSet('all', 'dark-normal', 'dark-reduced', 'light-normal', 'light-reduced')]
    [string[]]$Quadrants = @('all'),
    [string]$OutputDir = '',
    [string]$PrototypeHtml = '',
    # A project the `4b-project` scenario opens with the real core, instead of the demonstration.
    [string]$Workspace = '',
    # Rests the pointer on this pixel of the capture (`x,y`) before it is taken, for cards and tooltips.
    [string]$PointerAt = '',
    # Draws the scenario with a profile, such as `compact` (4G): its typefaces, colours and shadows.
    [Alias('Fonts')]
    [ValidateSet('', 'ikore-default', 'industrial', 'modern', 'compact', 'comfortable', 'high-contrast')]
    [string]$Look = '',
    # Exercise a change of monitor on the QA client only. Zero uses the physical display.
    [ValidateSet('0', '100', '125', '150', '200')]
    [int]$ScalePercent = 0,
    [ValidateRange(5, 120)]
    [int]$TimeoutSeconds = 25
)

$ErrorActionPreference = 'Stop'
$repositoryRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if ([string]::IsNullOrWhiteSpace($BinaryPath)) {
    $releaseBin = Join-Path $repositoryRoot 'target\release\ikore.exe'
    $debugBin = Join-Path $repositoryRoot 'target\debug\ikore.exe'
    $BinaryPath = if (Test-Path -LiteralPath $releaseBin) { $releaseBin } else { $debugBin }
}
$resolvedBinary = (Resolve-Path -LiteralPath $BinaryPath).Path

if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $repositoryRoot ("target\visual-qa\{0}" -f $Sublayer)
}
New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
$resolvedOutputDir = (Resolve-Path -LiteralPath $OutputDir).Path

# VisualQaScenario::id returns the canonical name, including for the short
# names accepted by open-visual-demo. Keep both in the manifest.
$scenarioAliases = @{
    '1' = '4a-shell'
    'true' = '4a-shell'
    '4a-overview' = '4a-shell'
    '4a-shell-learning' = '4a-learning'
    '4a-shell-palette' = '4a-palette'
    '4a-shell-collapsed' = '4a-collapsed'
    '4a-shell-home' = '4a-home'
    'demo-4a' = '4a-shell'
    'demo-4b' = '4b-overview'
    'demo-4c' = '4b-inside'
    'demo-4d2' = '4d2-week'
    'demo-4d3' = '4d3-explorer'
    'demo-4d5a' = '4d5a-queue'
    'demo-4d5b' = '4d5b-board'
    'demo-4e' = '4e-tab'
}

# Compare the actual left rail against the approved canvas for modal captures.
# A busy compositor can present the screen *behind* the modal on the first print.
$palettes = $null
if ($Look) {
    $palettePath = Join-Path $repositoryRoot 'crates/ikore-ui/src/appearance/approved_colors.json'
    $palettes = (Get-Content -LiteralPath $palettePath -Raw -Encoding utf8 | ConvertFrom-Json).profiles.$Look
}

$quadrantSpecs = @(
    @{ Name = 'dark-normal';   Theme = 'dark';  Reduced = '0' },
    @{ Name = 'dark-reduced';  Theme = 'dark';  Reduced = '1' },
    @{ Name = 'light-normal';  Theme = 'light'; Reduced = '0' },
    @{ Name = 'light-reduced'; Theme = 'light'; Reduced = '1' }
)
if ($Quadrants -notcontains 'all') {
    $quadrantSpecs = @($quadrantSpecs | Where-Object { $Quadrants -contains $_.Name })
}

Add-Type -AssemblyName System.Drawing
if ($null -eq ('IkoreVisualQa.Capture' -as [type])) {
    Add-Type -ReferencedAssemblies @('System.Drawing') -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

namespace IkoreVisualQa
{
    public static class Capture
    {
        private delegate bool EnumWindowsCallback(IntPtr window, IntPtr parameter);

        [StructLayout(LayoutKind.Sequential)]
        public struct RECT
        {
            public int Left;
            public int Top;
            public int Right;
            public int Bottom;
        }

        [DllImport("user32.dll")]
        private static extern bool EnumWindows(EnumWindowsCallback callback, IntPtr parameter);
        [DllImport("user32.dll")]
        private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);
        [DllImport("user32.dll")]
        private static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32.dll")]
        private static extern bool GetWindowRect(IntPtr window, out RECT rect);
        [DllImport("user32.dll")]
        private static extern bool PrintWindow(IntPtr hwnd, IntPtr hdcBlt, uint nFlags);
        [DllImport("user32.dll", SetLastError = true)]
        private static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
        [DllImport("user32.dll")]
        private static extern bool SetForegroundWindow(IntPtr window);
        [DllImport("user32.dll")]
        private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);
        [DllImport("user32.dll")]
        private static extern bool SetProcessDPIAware();
        [DllImport("dwmapi.dll")]
        private static extern int DwmFlush();

        private static bool _dpiInit = false;

        public static void EnsureDpiAware()
        {
            if (_dpiInit) { return; }
            _dpiInit = true;
            try
            {
                // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = (IntPtr)(-4)
                if (!SetProcessDpiAwarenessContext(new IntPtr(-4)))
                {
                    SetProcessDPIAware();
                }
            }
            catch
            {
                try { SetProcessDPIAware(); } catch { }
            }
        }

        public static IntPtr FindVisibleWindow(uint processId)
        {
            EnsureDpiAware();
            IntPtr found = IntPtr.Zero;
            EnumWindows(delegate(IntPtr hwnd, IntPtr param)
            {
                uint owner;
                GetWindowThreadProcessId(hwnd, out owner);
                if (owner == processId && IsWindowVisible(hwnd))
                {
                    RECT r;
                    if (GetWindowRect(hwnd, out r) && (r.Right - r.Left) >= 400 && (r.Bottom - r.Top) >= 300)
                    {
                        found = hwnd;
                        return false;
                    }
                }
                return true;
            }, IntPtr.Zero);
            return found;
        }

        public static void RenderClient(IntPtr hwnd, uint pid)
        {
            // Same request GPUI uses for its own redraw. Nothing is sent to a
            // different process if the capture window has already gone away.
            const uint WM_GPUI_FORCE_UPDATE_WINDOW = 0x0400 + 5;
            uint owner;
            GetWindowThreadProcessId(hwnd, out owner);
            if (owner != pid || !PostMessage(hwnd, WM_GPUI_FORCE_UPDATE_WINDOW, IntPtr.Zero, IntPtr.Zero))
                throw new InvalidOperationException("Could not refresh the QA window.");
        }

        public static int[] CaptureWindowPng(IntPtr hwnd, string outputPath, int canvas)
        {
            EnsureDpiAware();
            SetForegroundWindow(hwnd);
            try { DwmFlush(); } catch { }
            RECT rect;
            if (!GetWindowRect(hwnd, out rect))
            {
                throw new InvalidOperationException("GetWindowRect failed.");
            }
            int width = Math.Max(1, rect.Right - rect.Left);
            int height = Math.Max(1, rect.Bottom - rect.Top);
            using (Bitmap bmp = new Bitmap(width, height, PixelFormat.Format32bppArgb))
            {
                using (Graphics g = Graphics.FromImage(bmp))
                {
                    IntPtr hdc = g.GetHdc();
                    try
                    {
                        // PW_RENDERFULLCONTENT (0x00000002) captures DirectComposition/D3D GPUI surfaces.
                        const uint PW_RENDERFULLCONTENT = 0x00000002;
                        bool ok = PrintWindow(hwnd, hdc, PW_RENDERFULLCONTENT);
                        if (!ok)
                        {
                            PrintWindow(hwnd, hdc, 0);
                        }
                    }
                    finally
                    {
                        g.ReleaseHdc(hdc);
                    }
                }
                // Check visual variance across sampled pixels so a solid blank capture fails fast.
                Color first = bmp.GetPixel(width / 2, height / 2);
                int distinct = 0;
                for (int y = 24; y < height - 24; y += Math.Max(1, height / 24))
                {
                    for (int x = 24; x < width - 24; x += Math.Max(1, width / 24))
                    {
                        Color c = bmp.GetPixel(x, y);
                        if (Math.Abs(c.R - first.R) + Math.Abs(c.G - first.G) + Math.Abs(c.B - first.B) > 12)
                        {
                            distinct++;
                        }
                    }
                }
                if (canvas >= 0)
                {
                    int same = 0, total = 0;
                    // A modal dims the rail, including at the smallest test size.
                    for (int x = 20; x <= 36; x += 4)
                        for (int y = 100; y < height - 80; y += 20)
                        {
                            total++;
                            if ((bmp.GetPixel(x,y).ToArgb() & 0xffffff) == canvas) same++;
                        }
                    if (same * 3 > total) return null;
                }
                if (!String.IsNullOrEmpty(outputPath)) bmp.Save(outputPath, ImageFormat.Png);
                return new int[] { width, height, distinct };
            }
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct POINT
        {
            public int X;
            public int Y;
        }
        [DllImport("user32.dll")]
        private static extern bool ScreenToClient(IntPtr window, ref POINT point);

        // Moves the pointer the window sees, not the one of the desktop.
        public static void RestPointer(IntPtr hwnd, int x, int y)
        {
            EnsureDpiAware();
            const uint WM_MOUSEMOVE = 0x0200;
            RECT rect;
            GetWindowRect(hwnd, out rect);
            POINT point;
            point.X = rect.Left + x;
            point.Y = rect.Top + y;
            ScreenToClient(hwnd, ref point);
            IntPtr place = new IntPtr((point.Y << 16) | (point.X & 0xFFFF));
            PostMessage(hwnd, WM_MOUSEMOVE, IntPtr.Zero, place);
        }

        public static bool RequestClose(IntPtr hwnd)
        {
            const uint WM_CLOSE = 0x0010;
            return PostMessage(hwnd, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
        }
    }
}
'@
}

$runtimeRoot = Join-Path $repositoryRoot 'target\visual-qa\.runtime'
New-Item -ItemType Directory -Path $runtimeRoot -Force | Out-Null

$envKeys = @(
    'IKORE_DATA_DIR', 'HVC_DATA_DIR',
    'IKORE_VISUAL_QA_SCENARIO', 'IKORE_VISUAL_QA_THEME', 'IKORE_VISUAL_QA_SCALE',
    'IKORE_VISUAL_QA_REDUCED_MOTION', 'IKORE_VISUAL_QA_WINDOW_SIZE',
    'IKORE_VISUAL_QA_READY_FILE', 'IKORE_VISUAL_QA_EXIT_AFTER_MS',
    'IKORE_VISUAL_QA_WORKSPACE', 'IKORE_VISUAL_QA_PROFILE',
    'IKORE_VISUAL_QA_OFFER_PROFILES', 'IKORE_VISUAL_QA_FAIL_SAVES'
)
$savedEnv = @{}
foreach ($k in $envKeys) {
    $savedEnv[$k] = [Environment]::GetEnvironmentVariable($k, 'Process')
}

$results = [System.Collections.Generic.List[object]]::new()

try {
    foreach ($scenario in $Scenarios) {
        foreach ($winSize in $WindowSizes) {
            foreach ($quad in $quadrantSpecs) {
                $runId = [guid]::NewGuid().ToString('N')
                $dataDir = Join-Path $runtimeRoot $runId
                New-Item -ItemType Directory -Path $dataDir -Force | Out-Null
                $readyFile = Join-Path $dataDir 'ready.json'
                $pngName = "{0}{3}-{1}-{2}.png" -f $scenario, $winSize, $quad.Name, $(if ($Look) { "-$Look" })
                $pngPath = Join-Path $resolvedOutputDir $pngName
                Remove-Item -LiteralPath $pngPath -Force -ErrorAction SilentlyContinue

                $proc = $null
                try {
                    $env:IKORE_DATA_DIR = $dataDir
                    $env:HVC_DATA_DIR = $dataDir
                    $env:IKORE_VISUAL_QA_SCENARIO = $scenario
                    $env:IKORE_VISUAL_QA_SCALE = if ($ScalePercent) { "$ScalePercent" } else { '' }
                    $env:IKORE_VISUAL_QA_THEME = $quad.Theme
                    $env:IKORE_VISUAL_QA_REDUCED_MOTION = $quad.Reduced
                    $env:IKORE_VISUAL_QA_WINDOW_SIZE = $winSize
                    $env:IKORE_VISUAL_QA_READY_FILE = $readyFile
                    $env:IKORE_VISUAL_QA_WORKSPACE = $Workspace
                    $env:IKORE_VISUAL_QA_PROFILE = $Look
                    # The profiles are offered only in their own demonstration, until 12H.
                    $offers = $scenario -eq 'demo-4g' -or ($scenario -like '4g-*' -and $scenario -ne '4g-fonts')
                    $env:IKORE_VISUAL_QA_OFFER_PROFILES = if ($offers) { '1' } else { '' }
                    $env:IKORE_VISUAL_QA_FAIL_SAVES = if ($scenario -eq '4g-failed') { '1' } else { '' }
                    $env:IKORE_VISUAL_QA_EXIT_AFTER_MS = (($TimeoutSeconds + 5) * 1000).ToString()

                    $proc = Start-Process -FilePath $resolvedBinary -PassThru -WindowStyle Normal
                    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
                    $readyPayload = $null
                    while ([DateTime]::UtcNow -lt $deadline) {
                        Start-Sleep -Milliseconds 120
                        $proc.Refresh()
                        if ($proc.HasExited) {
                            throw "ikore.exe exited prematurely (code $($proc.ExitCode)) during $pngName"
                        }
                        if (Test-Path -LiteralPath $readyFile -PathType Leaf) {
                            try {
                                $readyPayload = Get-Content -LiteralPath $readyFile -Raw | ConvertFrom-Json
                                if ($readyPayload.status -eq 'ready') {
                                    break
                                }
                            } catch { }
                        }
                    }
                    if ($null -eq $readyPayload) {
                        throw "Timed out waiting for GPUI ready handshake for $pngName"
                    }
                    # A binary from before the profiles says nothing of them, and draws the v4.
                    $drawnLook = if ($readyPayload.PSObject.Properties['profile']) { $readyPayload.profile } else { 'v4' }
                    $wantedLook = if ($Look) { $Look } elseif ($offers) { 'ikore-default' } else { 'v4' }
                    if ($drawnLook -ne $wantedLook) {
                        throw "$pngName was drawn with the look of $drawnLook, not $wantedLook"
                    }
                    # This fixture changes mode while a draft is open, on purpose.
                    $expectedTheme = if ($scenario -ne '4g-conflict') { $quad.Theme } elseif ($quad.Theme -eq 'dark') { 'light' } else { 'dark' }
                    if ($ScalePercent) {
                        $width, $height = $winSize -split 'x'
                        if ($readyPayload.scaleFactor -ne ($ScalePercent / 100) -or
                            [Math]::Abs($readyPayload.viewportWidth - [int]$width) -gt 1 -or
                            [Math]::Abs($readyPayload.viewportHeight - [int]$height) -gt 1) {
                            throw "$pngName expected $winSize at $ScalePercent percent, got $($readyPayload.viewportWidth)x$($readyPayload.viewportHeight) at $($readyPayload.scaleFactor)"
                        }
                    }
                    $expectedScene = if ($scenarioAliases.ContainsKey($scenario)) { $scenarioAliases[$scenario] } else { $scenario }
                    if ($readyPayload.theme -ne $expectedTheme -or
                        $readyPayload.reducedMotion -ne ($quad.Reduced -eq '1') -or
                        $readyPayload.scenario -ne $expectedScene) {
                        throw "The rendered scene, theme or motion differs from $pngName"
                    }
                    # Allow one extra compositor flush after GPUI settles.
                    Start-Sleep -Milliseconds 220
                    $hwnd = [IkoreVisualQa.Capture]::FindVisibleWindow([uint32]$proc.Id)
                    if ($hwnd -eq [IntPtr]::Zero) {
                        throw "Could not find visible GPUI window for PID $($proc.Id) ($pngName)"
                    }
                    if ($PointerAt -match '^(\d+),(\d+)$') {
                        [IkoreVisualQa.Capture]::RestPointer($hwnd, [int]$Matches[1], [int]$Matches[2])
                        Start-Sleep -Milliseconds 900
                    }
                    $canvas = -1
                    if ($palettes -and ($expectedScene -eq '4a-palette' -or $expectedScene -eq 'demo-4g' -or
                        $expectedScene -like '4e-settings-*' -or ($expectedScene -like '4g-*' -and $expectedScene -ne '4g-fonts'))) {
                        $canvas = [Convert]::ToInt32($palettes.$expectedTheme.canvas.TrimStart('#'), 16)
                    }
                    $prints = 0
                    # A sheet without a scrim has no dimmed rail to check. A resize
                    # can queue two old buffers, including frames before the sheet
                    # opened. Drain them before reading the settled scene.
                    if ($ScalePercent -and $canvas -eq -1) {
                        for ($i = 0; $i -lt 2; $i++) {
                            [void][IkoreVisualQa.Capture]::CaptureWindowPng($hwnd, '', -1)
                            $prints++
                            [IkoreVisualQa.Capture]::RenderClient($hwnd, [uint32]$proc.Id)
                            Start-Sleep -Milliseconds 240
                        }
                    }
                    do {
                        if ($prints -gt 0) {
                            [IkoreVisualQa.Capture]::RenderClient($hwnd, [uint32]$proc.Id)
                            Start-Sleep -Milliseconds 360
                        }
                        $dims = [IkoreVisualQa.Capture]::CaptureWindowPng($hwnd, $pngPath, $canvas)
                        $prints++
                    } while ($null -eq $dims -and $prints -lt 8)
                    if ($null -eq $dims) { throw "The window behind the modal is still visible in $pngName" }
                    [void][IkoreVisualQa.Capture]::RequestClose($hwnd)
                    if (-not $proc.WaitForExit(5000)) {
                        Stop-Process -Id $proc.Id -Force
                        $proc.WaitForExit()
                    }
                    $nonBlank = ($dims[2] -ge 15)
                    $entry = [pscustomobject]@{
                        scenario        = $scenario
                        renderedScene   = $readyPayload.scenario
                        printAttempts   = $prints
                        windowSize      = $winSize
                        quadrant        = $quad.Name
                        requestedTheme  = $quad.Theme
                        theme           = $readyPayload.theme
                        simulatedScale  = ($ScalePercent -gt 0)
                        reducedMotion   = ($quad.Reduced -eq '1')
                        profile         = $drawnLook
                        profileVersion  = $readyPayload.profileVersion
                        coreAttached    = $readyPayload.coreAttached
                        viewportWidth   = $readyPayload.viewportWidth
                        viewportHeight  = $readyPayload.viewportHeight
                        scaleFactor     = $readyPayload.scaleFactor
                        capturedWidth   = $dims[0]
                        capturedHeight  = $dims[1]
                        distinctSamples = $dims[2]
                        nonBlank        = $nonBlank
                        file            = $pngPath
                    }
                    $results.Add($entry)
                    Write-Host ("[visual-qa] {0} ({1}x{2}, variance={3}) -> {4}" -f $pngName, $dims[0], $dims[1], $dims[2], $(if ($nonBlank) { 'OK' } else { 'WARN-LOW-VARIANCE' }))
                }
                finally {
                    if ($null -ne $proc -and -not $proc.HasExited) {
                        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
                        $proc.WaitForExit(3000) | Out-Null
                    }
                    if (Test-Path -LiteralPath $dataDir) {
                        Remove-Item -LiteralPath $dataDir -Recurse -Force -ErrorAction SilentlyContinue
                    }
                }
            }
        }
    }

    $prototypeCaptures = [System.Collections.Generic.List[object]]::new()
    if (-not [string]::IsNullOrWhiteSpace($PrototypeHtml) -and (Test-Path -LiteralPath $PrototypeHtml -PathType Leaf)) {
        $resolvedProto = (Resolve-Path -LiteralPath $PrototypeHtml).Path
        $protoStem = [System.IO.Path]::GetFileNameWithoutExtension($resolvedProto)
        $browserBin = @(
            'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe',
            'C:\Program Files\Microsoft\Edge\Application\msedge.exe',
            'C:\Program Files\Google\Chrome\Application\chrome.exe',
            'C:\Program Files (x86)\Google\Chrome\Application\chrome.exe'
        ) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
        if ($browserBin) {
            $protoSource = Get-Content -LiteralPath $resolvedProto -Raw -Encoding utf8
            foreach ($winSize in $WindowSizes) {
                $parts = $winSize -split '[xX]'
                if ($parts.Length -ne 2) { continue }
                foreach ($theme in @('dark', 'light')) {
                    $tmpHtml = Join-Path $runtimeRoot ("proto-{0}-{1}.html" -f ([guid]::NewGuid().ToString('N')), $theme)
                    $htmlBody = if ($theme -eq 'light') {
                        $protoSource -replace '<html([^>]*)>', '<html$1 data-theme="light">'
                    } else {
                        $protoSource
                    }
                    Set-Content -LiteralPath $tmpHtml -Value $htmlBody -Encoding utf8
                    $protoPngName = "prototype-{0}-{1}-{2}.png" -f $protoStem, $winSize, $theme
                    $protoPngPath = Join-Path $resolvedOutputDir $protoPngName
                    Remove-Item -LiteralPath $protoPngPath -Force -ErrorAction SilentlyContinue
                    $fileUri = ([System.Uri]$tmpHtml).AbsoluteUri
                    $argsList = @(
                        '--headless=new',
                        '--disable-gpu',
                        '--hide-scrollbars',
                        '--force-device-scale-factor=1',
                        '--virtual-time-budget=2500',
                        ("--window-size={0},{1}" -f $parts[0], $parts[1]),
                        ("--screenshot={0}" -f $protoPngPath),
                        $fileUri
                    )
                    $bProc = Start-Process -FilePath $browserBin -ArgumentList $argsList -PassThru -WindowStyle Hidden
                    [void]$bProc.WaitForExit(20000)
                    if (-not $bProc.HasExited) {
                        Stop-Process -Id $bProc.Id -Force -ErrorAction SilentlyContinue
                    }
                    Remove-Item -LiteralPath $tmpHtml -Force -ErrorAction SilentlyContinue
                    if (Test-Path -LiteralPath $protoPngPath -PathType Leaf) {
                        $prototypeCaptures.Add([pscustomobject]@{
                            prototype  = $protoStem
                            windowSize = $winSize
                            theme      = $theme
                            file       = $protoPngPath
                        })
                        Write-Host ("[visual-qa] prototype {0} -> OK" -f $protoPngName)
                    }
                }
            }
        } else {
            Write-Warning "[visual-qa] No local Edge/Chrome found; skipping HTML prototype reference capture."
        }
    }

    $manifestPath = Join-Path $resolvedOutputDir 'manifest.json'
    $manifest = [pscustomobject]@{
        schemaVersion     = 1
        sublayer          = $Sublayer
        binary            = $resolvedBinary
        generatedAt       = [DateTime]::UtcNow.ToString('o')
        totalCaptures     = $results.Count
        allNonBlank       = (@($results | Where-Object { -not $_.nonBlank }).Count -eq 0)
        captures          = $results
        prototypeCaptures = $prototypeCaptures
    }
    $manifest | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $manifestPath -Encoding utf8
    Write-Host ("[visual-qa] Manifest written to {0} ({1} captures)" -f $manifestPath, $results.Count)
    if (-not $manifest.allNonBlank) {
        throw "One or more visual QA captures appeared blank (low pixel variance)."
    }
}
finally {
    foreach ($k in $envKeys) {
        $v = $savedEnv[$k]
        if ($null -eq $v) {
            Remove-Item "Env:$k" -ErrorAction SilentlyContinue
        } else {
            Set-Item "Env:$k" $v
        }
    }
}
