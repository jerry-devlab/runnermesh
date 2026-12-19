param(
    [Parameter(Mandatory)][int]$DesktopProcessId,
    [ValidateSet('Inspect','Left','Right','Dismiss','SelectOpen','SelectExit','LeftEvent','RightEvent')][string]$Action = 'Inspect'
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class TrayProof {
    public delegate bool WindowVisitor(IntPtr window, IntPtr data);
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int left, top, right, bottom; }
    [StructLayout(LayoutKind.Sequential)]
    public struct Point { public int x, y; }
    [StructLayout(LayoutKind.Sequential)]
    public struct IconId { public int length; public IntPtr window; public uint id; public Guid guid; }
    [DllImport("user32.dll")] public static extern bool EnumWindows(WindowVisitor visit, IntPtr data);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr window, StringBuilder result, int length);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr window, StringBuilder result, int length);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern int GetMenuItemCount(IntPtr menu);
    [DllImport("user32.dll")] public static extern uint GetMenuItemID(IntPtr menu, int position);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetMenuString(IntPtr menu, uint item, StringBuilder text, int maxLength, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr window, ref Point point);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(long packed);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int x, int y, uint data, UIntPtr more);
    [DllImport("shell32.dll")] public static extern int Shell_NotifyIconGetRect(ref IconId id, out Rect rect);
    public static IntPtr[] Find(uint pid, string kind, bool visible) {
        var found = new List<IntPtr>();
        EnumWindows((window, data) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            var name = new StringBuilder(255);
            GetClassName(window, name, name.Capacity);
            if ((pid == 0 || pid == owner) && (!visible || IsWindowVisible(window)) &&
                name.ToString() == kind) found.Add(window);
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
    public static string Name(IntPtr window) {
        var name = new StringBuilder(255);
        GetWindowText(window, name, name.Capacity);
        return name.ToString();
    }
    public static IntPtr VisibleNamed(uint pid, string title) {
        var result = IntPtr.Zero;
        EnumWindows((window, data) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner != pid || !IsWindowVisible(window) || Name(window) != title) return true;
            result = window;
            return false;
        }, IntPtr.Zero);
        return result;
    }
    public static bool TryRect(IntPtr window, uint number, out Rect rect) {
        var id = new IconId { length = Marshal.SizeOf<IconId>(), window = window, id = number };
        return Shell_NotifyIconGetRect(ref id, out rect) == 0;
    }
    public static string[] MenuLabels(IntPtr window) {
        var menu = SendMessage(window, 0x01E1, IntPtr.Zero, IntPtr.Zero);
        var labels = new List<string>();
        for (uint i = 0; i < GetMenuItemCount(menu); i++) {
            var text = new StringBuilder(255);
            if (GetMenuString(menu, i, text, text.Capacity, 0x0400) > 0) labels.Add(text.ToString());
        }
        return labels.ToArray();
    }
    public static uint MenuCommand(IntPtr window, string label) {
        var menu = SendMessage(window, 0x01E1, IntPtr.Zero, IntPtr.Zero);
        for (uint i = 0; i < GetMenuItemCount(menu); i++) {
            var text = new StringBuilder(255);
            GetMenuString(menu, i, text, text.Capacity, 0x0400);
            if (text.ToString() == label) return GetMenuItemID(menu, (int)i);
        }
        return uint.MaxValue;
    }
}
'@

[void][TrayProof]::SetThreadDpiAwarenessContext([IntPtr](-4))
$trayWindows = @([TrayProof]::Find($DesktopProcessId, 'tray_icon_app', $false))
if ($trayWindows.Count -ne 1) { throw "Expected one native tray window for PID $DesktopProcessId" }
$tray = $trayWindows[0]
$rect = [TrayProof+Rect]::new()
$iconId = $null
for ($id = 0; $id -lt 16; $id++) {
    if ([TrayProof]::TryRect($tray, $id, [ref]$rect)) { $iconId = $id; break }
}
$menus = @([TrayProof]::Find($DesktopProcessId, '#32768', $true))
$popup = [TrayProof]::VisibleNamed($DesktopProcessId,'RunnerMesh 状态')
$popupRect = [TrayProof+Rect]::new()
$popupFound = $popup -ne [IntPtr]::Zero -and [TrayProof]::GetWindowRect($popup,[ref]$popupRect)
$clientRect = [TrayProof+Rect]::new()
$clientOrigin = [TrayProof+Point]::new()
$clientFound = $popupFound -and [TrayProof]::GetClientRect($popup,[ref]$clientRect) -and [TrayProof]::ClientToScreen($popup,[ref]$clientOrigin)
switch ($Action) {
    { $_ -in 'LeftEvent','RightEvent' } {
        $message = if ($_ -eq 'LeftEvent') { 0x0202 } else { 0x0205 }
        if (![TrayProof]::PostMessage($tray, 6002, [IntPtr]($iconId ?? 0), [IntPtr]$message)) {
            throw 'Failed to deliver the registered Win32 tray callback'
        }
    }
    { $_ -in 'Left','Right' } {
        if ($null -eq $iconId) { throw 'Explorer exposes no tray icon rectangle' }
        $x = [int](($rect.left + $rect.right) / 2)
        $y = [int](($rect.top + $rect.bottom) / 2)
        $under = [TrayProof]::WindowFromPoint(([long]$y -shl 32) -bor ([long]$x -band 0xFFFFFFFFL))
        $owner = 0u
        [void][TrayProof]::GetWindowThreadProcessId($under, [ref]$owner)
        if ((Get-Process -Id $owner -ErrorAction Stop).ProcessName -ne 'explorer') { throw 'Tray icon rectangle is obscured' }
        if (![TrayProof]::SetCursorPos($x, $y)) { throw 'Cannot position pointer over Explorer tray icon' }
        $flags = if ($_ -eq 'Left') { 2,4 } else { 8,16 }
        foreach ($flag in $flags) { [TrayProof]::mouse_event($flag, 0, 0, 0, [UIntPtr]::Zero) }
    }
    { $_ -in 'Dismiss','SelectOpen' } {
        if ($menus.Count -ne 1) { throw 'Expected one visible RunnerMesh native menu' }
        if ($_ -eq 'SelectOpen') {
            [void][TrayProof]::PostMessage($menus[0], 0x0100, [IntPtr]0x28, [IntPtr]0)
        }
        $key = if ($_ -eq 'Dismiss') { 0x1b } else { 0x0d }
        [void][TrayProof]::PostMessage($menus[0], 0x0100, [IntPtr]$key, [IntPtr]0)
    }
    'SelectExit' {
        if ($menus.Count -ne 1) { throw 'Expected one visible RunnerMesh native menu' }
        $command = [TrayProof]::MenuCommand($menus[0],'退出 RunnerMesh 桌面端')
        if ($command -eq [uint32]::MaxValue) { throw 'The Desktop exit menu command was not found' }
        [void][TrayProof]::PostMessage($menus[0], 0x0100, [IntPtr]0x1b, [IntPtr]0)
        [void][TrayProof]::PostMessage($tray, 0x0111, [IntPtr]$command, [IntPtr]0)
    }
}
[ordered]@{
    process_id = $DesktopProcessId
    action = $Action
    tray_window = $tray.ToInt64()
    id = $iconId
    icon_rect = if ($null -ne $iconId) { @($rect.left, $rect.top, $rect.right, $rect.bottom) }
    visible_native_menus = $menus.Count
    popup_rect = if ($popupFound) { @($popupRect.left, $popupRect.top, $popupRect.right, $popupRect.bottom) }
    popup_client = if ($clientFound) { @($clientOrigin.x, $clientOrigin.y, ($clientOrigin.x + $clientRect.right), ($clientOrigin.y + $clientRect.bottom)) }
    popup_dpi = if ($popupFound) { [TrayProof]::GetDpiForWindow($popup) }
    menu_labels = if ($Action -eq 'Inspect' -and $menus.Count -eq 1) { @([TrayProof]::MenuLabels($menus[0])) }
} | ConvertTo-Json -Compress
