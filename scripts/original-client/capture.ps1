# Captures the original client at camera bookmarks stored in a fixture save.
# See docs/original-client.md for the fixture, the manual load step and limits.
#
#   capture.ps1 -Phase Launch    check that nothing else holds the client or its
#                                DCCache, then start the client (affinity 1, then up
#                                to 16 cores once its window exists)
#   capture.ps1 -Phase Capture   save already loaded and paused: recall each bookmark,
#                                capture walls up (the client hides the roof slopes
#                                there, see docs), then walls down
#   capture.ps1 -Phase Quit      close the client and wait until DCCache is free
#   capture.ps1 -Phase Restore   undo a virtual display session left over by a failed run
#
# -VirtualDisplay (with Launch) runs the client on the virtual display while the
# physical monitors stay dark; Quit and Restore undo it (virtual-display.ps1).
# Capture needs an elevated PowerShell when another window holds the foreground lock.
#
# Paths come from OPENHOOD_GAME_DIR (installation) and OPENHOOD_USER_DIR (user
# folder with DCCache and Saves) unless given as parameters.
param(
    [ValidateSet('Launch', 'Capture', 'Quit', 'Restore')][string]$Phase = 'Capture',
    [string]$GameDir = $env:OPENHOOD_GAME_DIR,
    [string]$UserDir = $env:OPENHOOD_USER_DIR,
    [string]$OutDir,
    [string]$Executable = 'TS3W.exe',
    [int]$SettleMilliseconds = 2500,
    [int]$TimeoutSeconds = 240,
    [switch]$VirtualDisplay,
    [int]$SessionMinutes = 15
)
$ErrorActionPreference = 'Stop'
$processName = [IO.Path]::GetFileNameWithoutExtension($Executable)

# Bookmark key -> view name prefix in the views JSON.
$Views = [ordered]@{ '5' = 'front-left-3q'; '6' = 'top-down'; '7' = 'right-side-3q' }

function Get-LockedCache {
    if (-not $UserDir) { throw 'Set OPENHOOD_USER_DIR or pass -UserDir.' }
    $cache = Join-Path $UserDir 'DCCache'
    if (-not (Test-Path $cache)) { return @() }
    $locked = @()
    foreach ($file in Get-ChildItem $cache -Filter 'dcdb*.dbc') {
        try { ([IO.File]::Open($file.FullName, 'Open', 'ReadWrite', 'None')).Close() }
        catch { $locked += $file.Name }
    }
    $locked
}

function Get-Client {
    $client = Get-Process $processName -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $client -or $client.MainWindowHandle -eq 0) { throw 'The original client is not running.' }
    $client
}

function Start-Client {
    if (-not $GameDir) { throw 'Set OPENHOOD_GAME_DIR or pass -GameDir.' }
    $busy = Get-Process | Where-Object { $_.ProcessName -match "^($processName|openhood.*|.*scripthost.*|p01.*)$" }
    if ($busy) { throw "Busy: $($busy.ProcessName -join ', ') is running; retry later." }
    $locked = Get-LockedCache
    if ($locked) { throw "DCCache locked by another job: $($locked -join ', '); retry later." }
    $bin = Join-Path $GameDir 'Game\Bin'
    # start /affinity applies before the first instruction runs; the client divides
    # by zero during start-up on many-core CPUs otherwise.
    $arguments = "/c start `"original`" /D `"$bin`" /affinity 1 `"$(Join-Path $bin $Executable)`""
    Start-Process -FilePath $env:ComSpec -ArgumentList $arguments -WindowStyle Hidden
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    do {
        Start-Sleep -Seconds 3
        $client = Get-Process $processName -ErrorAction SilentlyContinue | Select-Object -First 1
    } until (($client -and $client.MainWindowHandle -ne 0) -or (Get-Date) -gt $deadline)
    if (-not $client -or $client.MainWindowHandle -eq 0) { throw 'The client window did not appear in time.' }
    $cores = [Environment]::ProcessorCount
    $mask = if ($cores -ge 63) { [Int64]::MaxValue } else { ([Int64]1 -shl $cores) - 1 }
    $client.ProcessorAffinity = [IntPtr]([Math]::Min($mask, 0xFFFF))
    'Client pid {0}, affinity 0x{1:X}. Load the fixture save, pause, then run -Phase Capture.' -f $client.Id, [Int64]$client.ProcessorAffinity
}

function Initialize-Win32 {
    Add-Type -AssemblyName System.Drawing, System.Windows.Forms
    if (-not ('OhWin' -as [type])) {
        Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class OhWin {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
}
'@
    }
}

function Send-ClientKeys([IntPtr]$Window, [string]$Keys) {
    [void][OhWin]::SetForegroundWindow($Window)
    Start-Sleep -Milliseconds 300
    if ([OhWin]::GetForegroundWindow() -ne $Window) {
        throw 'Windows kept another window in front of the client; run -Phase Capture from an elevated PowerShell.'
    }
    [System.Windows.Forms.SendKeys]::SendWait($Keys)
}

# PrintWindow with PW_RENDERFULLCONTENT reads the composed client area; a black probe
# means the swap chain was not shared, so the visible screen is copied instead.
function Save-ClientArea([IntPtr]$Window, [string]$Path) {
    $rect = New-Object OhWin+RECT
    [void][OhWin]::GetClientRect($Window, [ref]$rect)
    $origin = New-Object OhWin+POINT
    [void][OhWin]::ClientToScreen($Window, [ref]$origin)
    $bitmap = New-Object System.Drawing.Bitmap ($rect.R - $rect.L), ($rect.B - $rect.T)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $dc = $graphics.GetHdc()
    $printed = [OhWin]::PrintWindow($Window, $dc, 3)
    $graphics.ReleaseHdc($dc)
    $probe = $bitmap.GetPixel([int]($bitmap.Width / 2), [int]($bitmap.Height / 3))
    if (-not $printed -or ($probe.R + $probe.G + $probe.B) -eq 0) {
        [void][OhWin]::SetForegroundWindow($Window)
        Start-Sleep -Milliseconds 300
        $graphics.CopyFromScreen($origin.X, $origin.Y, 0, 0, $bitmap.Size)
    }
    $graphics.Dispose()
    $bitmap.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bitmap.Dispose()
    $Path
}

if ($VirtualDisplay -or $Phase -in 'Quit', 'Restore') { . (Join-Path $PSScriptRoot 'virtual-display.ps1') }

switch ($Phase) {
    'Launch' {
        if ($VirtualDisplay) {
            Enter-VirtualDisplay $SessionMinutes
            try { Start-Client } catch { Exit-VirtualDisplay; throw }
        } else {
            Start-Client
        }
    }
    'Restore' { Exit-VirtualDisplay }
    'Capture' {
        if (-not $OutDir) { throw 'Pass -OutDir for the captures.' }
        Initialize-Win32
        $client = Get-Client
        New-Item -ItemType Directory -Force $OutDir | Out-Null
        foreach ($key in $Views.Keys) {
            $name = $Views[$key]
            Send-ClientKeys $client.MainWindowHandle $key
            Send-ClientKeys $client.MainWindowHandle '{HOME}{HOME}{HOME}'
            Start-Sleep -Milliseconds $SettleMilliseconds
            Save-ClientArea $client.MainWindowHandle (Join-Path $OutDir "$name-roof.png")
            Send-ClientKeys $client.MainWindowHandle '{END}{END}{END}'
            Start-Sleep -Milliseconds $SettleMilliseconds
            Save-ClientArea $client.MainWindowHandle (Join-Path $OutDir "$name-walls-down.png")
        }
    }
    'Quit' {
        try {
            $client = Get-Client
            [void]$client.CloseMainWindow()
            'If the client asks whether to save the town, answer "Just quit" to keep the fixture unchanged.'
            $deadline = (Get-Date).AddMinutes(3)
            while ((Get-Process -Id $client.Id -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) {
                Start-Sleep -Seconds 3
            }
            if (Get-Process -Id $client.Id -ErrorAction SilentlyContinue) { throw 'The client is still running.' }
            $locked = Get-LockedCache
            if ($locked) { throw "DCCache still locked: $($locked -join ', ')" }
            'Client closed, DCCache free.'
        } finally {
            Exit-VirtualDisplay
        }
    }
}
