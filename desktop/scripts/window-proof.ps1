param(
    [Parameter(Mandatory)][int]$WindowProcessId,
    [int]$Milliseconds = 0,
    [int]$WidthCss = 0,
    [int]$HeightCss = 0
)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class DesktopWindowProof {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hwnd, IntPtr insertAfter, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr value);
}
'@
$null = [DesktopWindowProof]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
$process = Get-Process -Id $WindowProcessId
if ($process.ProcessName -ne 'runnermesh-desktop') { throw 'PID is not the RunnerMesh desktop candidate' }
$hwnd = $process.MainWindowHandle
if ($hwnd -eq [IntPtr]::Zero) { throw 'Desktop HWND is not ready' }
[uint32]$actual = 0
$null = [DesktopWindowProof]::GetWindowThreadProcessId($hwnd, [ref]$actual)
if ($actual -ne $WindowProcessId) { throw 'Desktop HWND ownership changed' }
$dpi = [DesktopWindowProof]::GetDpiForWindow($hwnd)
if ($WidthCss -gt 0 -and $HeightCss -gt 0) {
    if (-not [DesktopWindowProof]::SetWindowPos($hwnd, [IntPtr]::Zero, 0, 0, [int]($WidthCss * $dpi / 96), [int]($HeightCss * $dpi / 96), 0x16)) { throw 'Native resize failed' }
}
function Read-Rect {
    $rect = New-Object DesktopWindowProof+Rect
    if (-not [DesktopWindowProof]::GetWindowRect($hwnd, [ref]$rect)) { throw 'Native window rectangle unavailable' }
    ,@($rect.Left, $rect.Top, $rect.Right, $rect.Bottom)
}
if ($Milliseconds -gt 0) { 'READY' }
$timer = [Diagnostics.Stopwatch]::StartNew()
$frames = [Collections.Generic.List[object]]::new()
do {
    $frames.Add((Read-Rect))
    if ($Milliseconds -gt 0) { Start-Sleep -Milliseconds 8 }
} while ($timer.ElapsedMilliseconds -lt $Milliseconds)
[pscustomobject]@{ dpi = $dpi; frames = $frames } | ConvertTo-Json -Compress -Depth 4
