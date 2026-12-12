# Virtual display session for capturing the original client while the physical
# monitors stay dark. Dot-sourced by capture.ps1; see docs/original-client.md.
#
# Enter-VirtualDisplay saves the monitor layout and the display-off timeouts to a
# state file, makes the virtual display the only desktop display, sets the timeouts
# to "never" and starts a helper that keeps the display power state on.
# Exit-VirtualDisplay undoes all of it from the state file.

$script:VdState = Join-Path $env:LOCALAPPDATA 'OpenHood\virtual-display-state.json'

if (-not ('OhDisplay' -as [type])) {
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class OhDisplay {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct DISPLAY_DEVICE {
        public int cb;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string DeviceName;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceString;
        public int StateFlags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceID;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceKey;
    }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct DEVMODE {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName;
        public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
        public int dmFields, dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput;
        public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName;
        public short dmLogPixels;
        public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency;
        public int dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2;
        public int dmPanningWidth, dmPanningHeight;
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern bool EnumDisplayDevices(string device, int index, ref DISPLAY_DEVICE d, int flags);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern bool EnumDisplaySettings(string device, int mode, ref DEVMODE m);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int ChangeDisplaySettingsEx(string device, ref DEVMODE m, IntPtr hwnd, int flags, IntPtr param);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int ChangeDisplaySettingsEx(string device, IntPtr m, IntPtr hwnd, int flags, IntPtr param);
}
'@
}

function Get-DisplayLayout {
    $result = @()
    for ($i = 0; ; $i++) {
        $device = New-Object OhDisplay+DISPLAY_DEVICE
        $device.cb = [Runtime.InteropServices.Marshal]::SizeOf($device)
        if (-not [OhDisplay]::EnumDisplayDevices([NullString]::Value, $i, [ref]$device, 0)) { break }
        $mode = New-Object OhDisplay+DEVMODE
        $mode.dmSize = [Runtime.InteropServices.Marshal]::SizeOf($mode)
        [void][OhDisplay]::EnumDisplaySettings($device.DeviceName, -1, [ref]$mode)
        $result += [pscustomobject]@{
            Name     = $device.DeviceName
            Adapter  = $device.DeviceString
            Attached = [bool]($device.StateFlags -band 1)
            Primary  = [bool]($device.StateFlags -band 4)
            X = $mode.dmPositionX; Y = $mode.dmPositionY
            Width = $mode.dmPelsWidth; Height = $mode.dmPelsHeight
        }
    }
    $result
}

# Stages one display: a zero size detaches it. Applied together by Submit-DisplayLayout.
function Set-DisplayMode([string]$Name, [int]$X, [int]$Y, [int]$Width, [int]$Height, [bool]$Primary) {
    $mode = New-Object OhDisplay+DEVMODE
    $mode.dmSize = [Runtime.InteropServices.Marshal]::SizeOf($mode)
    $mode.dmFields = 0x20 -bor 0x80000 -bor 0x100000      # position, width, height
    $mode.dmPositionX = $X; $mode.dmPositionY = $Y; $mode.dmPelsWidth = $Width; $mode.dmPelsHeight = $Height
    $flags = 0x10000001                                    # CDS_UPDATEREGISTRY | CDS_NORESET
    if ($Primary) { $flags = $flags -bor 0x10 }            # CDS_SET_PRIMARY
    $code = [OhDisplay]::ChangeDisplaySettingsEx($Name, [ref]$mode, [IntPtr]::Zero, $flags, [IntPtr]::Zero)
    if ($code -ne 0) { throw "Display $Name rejected the mode (code $code)." }
}

function Submit-DisplayLayout {
    $code = [OhDisplay]::ChangeDisplaySettingsEx([NullString]::Value, [IntPtr]::Zero, [IntPtr]::Zero, 0, [IntPtr]::Zero)
    if ($code -ne 0) { throw "Windows did not apply the display layout (code $code)." }
    Start-Sleep -Seconds 2
}

# Display-off timeouts of the active power scheme in seconds: AC first, then DC.
function Get-DisplayTimeouts {
    $values = powercfg /query SCHEME_CURRENT SUB_VIDEO VIDEOIDLE |
        Select-String ':\s*0x([0-9a-fA-F]{8})\s*$' |
        ForEach-Object { [Convert]::ToInt32($_.Matches[0].Groups[1].Value, 16) }
    # The last two indices of the setting are the current AC and DC values.
    @($values)[-2..-1]
}

function Set-DisplayTimeouts([int]$Ac, [int]$Dc) {
    powercfg /setacvalueindex SCHEME_CURRENT SUB_VIDEO VIDEOIDLE $Ac
    powercfg /setdcvalueindex SCHEME_CURRENT SUB_VIDEO VIDEOIDLE $Dc
    powercfg /setactive SCHEME_CURRENT
}

# The client stalls while Windows reports the display as off, whichever display it
# is on; the helper asks for "display on" every 2 s and holds ES_DISPLAY_REQUIRED.
$script:KeepOnScript = @'
Add-Type 'using System;using System.Runtime.InteropServices;public static class On{[DllImport("user32.dll")]public static extern IntPtr SendMessageTimeout(IntPtr h,uint m,IntPtr w,IntPtr l,uint f,uint t,out IntPtr r);[DllImport("kernel32.dll")]public static extern uint SetThreadExecutionState(uint f);}'
[void][On]::SetThreadExecutionState([uint32]2147483651)
$r = [IntPtr]::Zero
$end = (Get-Date).AddMinutes(MINUTES)
while ((Get-Date) -lt $end) {
    [void][On]::SendMessageTimeout([IntPtr]0xffff, 0x0112, [IntPtr]0xF170, [IntPtr](-1), 2, 1000, [ref]$r)
    Start-Sleep -Seconds 2
}
'@

function Enter-VirtualDisplay([int]$Minutes = 15) {
    if (Test-Path $script:VdState) { throw "A virtual display session is still recorded in $script:VdState; run -Phase Restore first." }
    $layout = Get-DisplayLayout
    $virtual = $layout | Where-Object { $_.Adapter -match 'Virtual Display' } | Select-Object -First 1
    if (-not $virtual) { throw 'No virtual display adapter found; install the Virtual Display Driver first (docs/original-client.md).' }
    $ac, $dc = Get-DisplayTimeouts
    New-Item -ItemType Directory -Force (Split-Path $script:VdState) | Out-Null
    $state = [pscustomobject]@{
        Layout = @($layout | Where-Object Attached); Virtual = $virtual.Name
        TimeoutAc = $ac; TimeoutDc = $dc; KeepOnPid = 0
    }
    $state | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 $script:VdState

    Set-DisplayMode $virtual.Name 0 0 1920 1080 $true
    foreach ($display in $state.Layout) { Set-DisplayMode $display.Name 0 0 0 0 $false }
    Submit-DisplayLayout
    Set-DisplayTimeouts 0 0
    $code = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($script:KeepOnScript.Replace('MINUTES', "$Minutes")))
    $helper = Start-Process powershell -ArgumentList '-NoProfile', '-WindowStyle', 'Hidden', '-EncodedCommand', $code -WindowStyle Hidden -PassThru
    $state.KeepOnPid = $helper.Id
    $state | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 $script:VdState
    "Virtual display $($virtual.Name) is the only display for up to $Minutes min; timeouts were AC $ac s, DC $dc s."
}

function Exit-VirtualDisplay {
    if (-not (Test-Path $script:VdState)) { return 'No virtual display session to restore.' }
    $state = Get-Content -Raw $script:VdState | ConvertFrom-Json
    if ($state.KeepOnPid) { Stop-Process -Id $state.KeepOnPid -ErrorAction SilentlyContinue }
    Set-DisplayTimeouts $state.TimeoutAc $state.TimeoutDc
    # DisplaySwitch re-enables the physical outputs; the saved positions then
    # restore the exact arrangement and the primary display.
    & "$env:windir\System32\DisplaySwitch.exe" /extend
    Start-Sleep -Seconds 4
    foreach ($display in $state.Layout) {
        Set-DisplayMode $display.Name $display.X $display.Y $display.Width $display.Height $display.Primary
    }
    Set-DisplayMode $state.Virtual 0 0 0 0 $false
    Submit-DisplayLayout
    Remove-Item $script:VdState
    "Restored $(@($state.Layout).Count) display(s) and timeouts AC $($state.TimeoutAc) s, DC $($state.TimeoutDc) s."
}
