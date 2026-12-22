# Per-run temporary folder for the test suite (docs/testing.md, "Temporary files").
#
# Tests create their directories with `tempfile` under TEMP. A killed test, or a
# directory whose removal fails on a Windows file lock, stays behind, so each run
# gets its own folder and removes it at the end. Dot-source this file.
# Windows only: elsewhere both functions do nothing.

function Start-IkoreTestTemp {
    if ($env:OS -ne 'Windows_NT') { return $null }
    $name = '{0}-{1}' -f [datetime]::UtcNow.ToString('MMddHHmmss'), $PID
    $path = Join-Path (Join-Path ([IO.Path]::GetTempPath()) 'ikore-tests') $name
    if (Test-Path -LiteralPath $path) { throw "The test temporary folder '$path' already exists." }
    [IO.Directory]::CreateDirectory($path) | Out-Null
    $state = [pscustomobject]@{ Path = $path; Temp = $env:TEMP; Tmp = $env:TMP }
    $env:TEMP = $path
    $env:TMP = $path
    return $state
}

# Counts what the tests left behind, without following junctions or symlinks.
function Measure-IkoreTestTemp([string]$path) {
    $entries = 0
    $bytes = [long]0
    $unread = 0
    $pending = New-Object System.Collections.Generic.Stack[string]
    $pending.Push('\\?\' + $path)
    $first = $true
    while ($pending.Count -gt 0) {
        try {
            $items = @((New-Object IO.DirectoryInfo($pending.Pop())).GetFileSystemInfos())
        } catch {
            $unread++
            continue
        }
        if ($first) { $entries = $items.Count; $first = $false }
        foreach ($item in $items) {
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
            if ($item -is [IO.DirectoryInfo]) { $pending.Push($item.FullName) }
            else { $bytes += $item.Length }
        }
    }
    return [pscustomobject]@{ Entries = $entries; Bytes = $bytes; Unread = $unread }
}

# Restores TEMP/TMP, reports the leftovers and removes the folder of this run.
# IKORE_KEEP_TEST_TEMP=1 keeps it for a diagnosis run.
function Stop-IkoreTestTemp($state) {
    if ($null -eq $state) { return }
    $env:TEMP = $state.Temp
    $env:TMP = $state.Tmp
    if (-not [IO.Directory]::Exists($state.Path)) { return }
    $left = Measure-IkoreTestTemp $state.Path
    Write-Output ("Test temporary folder: {0} entr(ies) left, {1:N1} MiB ({2} unreadable)." -f
        $left.Entries, ($left.Bytes / 1MB), $left.Unread)
    if ($env:IKORE_KEEP_TEST_TEMP -eq '1') {
        Write-Output "Kept: $($state.Path)"
        return
    }
    # `rd` removes junctions without following them; `\\?\` reaches long paths.
    & cmd.exe /d /c "rd /s /q `"\\?\$($state.Path)`""
    if ([IO.Directory]::Exists($state.Path)) {
        Write-Warning "Could not remove all of '$($state.Path)'; a process may still hold files there."
    }
}
