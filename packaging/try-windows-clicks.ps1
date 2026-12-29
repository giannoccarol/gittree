# Clicks the header of an installed GitTree on a CI machine with a real mouse.
# Windows itself decides there what a press does, so no other test sees it.
param([Parameter(Mandatory)][string]$Program)
$ErrorActionPreference = 'Stop'
if ($env:CI -ne 'true') { throw 'Only for CI machines' }

Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Mouse {
  public struct Point { public int X, Y; }
  public struct Rect { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr window, ref Point point);
  [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
  [StructLayout(LayoutKind.Sequential)] struct Cursor { public int Size, Flags; public IntPtr Handle; public Point At; }
  [DllImport("user32.dll")] static extern bool GetCursorInfo(ref Cursor cursor);
  [DllImport("user32.dll")] static extern IntPtr LoadCursor(IntPtr program, IntPtr name);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr window, int how);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr window);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
  public static string Place(IntPtr window) {
    Rect r; GetWindowRect(window, out r);
    return r.Left + "," + r.Top + " " + (r.Right - r.Left) + "x" + (r.Bottom - r.Top);
  }
  // A negative x counts from the right side of the window. Gives the pointer.
  public static string Move(IntPtr window, int x, int y) {
    Rect r; GetClientRect(window, out r);
    Point p; p.X = x < 0 ? r.Right + x : x; p.Y = y;
    ClientToScreen(window, ref p);
    SetCursorPos(p.X - 1, p.Y);
    // Windows shows no pointer until a mouse has moved, and the line above
    // is not a movement for it.
    mouse_event(1, 1, 0, 0, UIntPtr.Zero);
    System.Threading.Thread.Sleep(100);
    SetCursorPos(p.X, p.Y);
    System.Threading.Thread.Sleep(300);
    var cursor = new Cursor(); cursor.Size = Marshal.SizeOf(typeof(Cursor));
    GetCursorInfo(ref cursor);
    if (cursor.Handle == IntPtr.Zero) return "none";
    if (cursor.Handle == LoadCursor(IntPtr.Zero, (IntPtr)32649)) return "hand";
    if (cursor.Handle == LoadCursor(IntPtr.Zero, (IntPtr)32512)) return "arrow";
    return "another, " + cursor.Handle + " flags " + cursor.Flags;
  }
  public static void Click(IntPtr window, int x, int y) {
    Move(window, x, y);
    mouse_event(2, 0, 0, 0, UIntPtr.Zero);
    System.Threading.Thread.Sleep(80);
    mouse_event(4, 0, 0, 0, UIntPtr.Zero);
    System.Threading.Thread.Sleep(1500);
  }
}
'@

$second = Join-Path $env:RUNNER_TEMP 'second'
git init -q $second
$data = Join-Path $env:APPDATA 'gittree'
New-Item -ItemType Directory -Force $data | Out-Null
$list = Join-Path $data 'repos.json'
$repositories = @(@{ path = $PWD.Path; name = 'gittree' }, @{ path = $second; name = 'second' })
foreach ($repository in $repositories) { $repository.addedAt = '2026-01-01T00:00:00.000Z' }
[IO.File]::WriteAllText($list, (@{ repos = $repositories; activeRepoIndex = 0 } | ConvertTo-Json -Depth 4))

$process = Start-Process $Program -PassThru
Start-Sleep 12
$process.Refresh()
$window = $process.MainWindowHandle
if ($window -eq [IntPtr]::Zero) { throw 'GitTree has no window' }
[Mouse]::SetForegroundWindow($window) | Out-Null
$failures = @()
function Test-That([string]$What, [bool]$Right) {
  Write-Host "$(if ($Right) { 'ok    ' } else { 'FAILED' }) $What"
  if (-not $Right) { $script:failures += $What }
}

if ([Mouse]::IsZoomed($window)) { [Mouse]::ShowWindow($window, 9) | Out-Null; Start-Sleep 1 }
$place = [Mouse]::Place($window)
Write-Host "Window at $place"
function Test-Pointer([string]$What, [string]$Wanted, [int]$X, [int]$Y) {
  $pointer = [Mouse]::Move($window, $X, $Y)
  Test-That "$What has the $Wanted (it is: $pointer)" ($pointer -eq $Wanted)
}
Test-Pointer 'an empty place of the toolbar' 'arrow' 480 77
Test-Pointer 'a tab' 'hand' 198 27
Test-Pointer 'a button of the header' 'hand' -231 27
Test-Pointer 'a button of the toolbar' 'hand' 167 77
[Mouse]::Click($window, 198, 27)
Test-That 'a click on a tab opens its repository' ((Get-Content -Raw $list | ConvertFrom-Json).activeRepoIndex -eq 1)
Test-That 'a click on a tab leaves the window in its place' ([Mouse]::Place($window) -eq $place)
[Mouse]::Click($window, -231, 27)
$preferences = Join-Path $data 'preferences.json'
Test-That 'the theme button changes the colors' ((Test-Path $preferences) -and (Get-Content -Raw $preferences | ConvertFrom-Json).appearance -eq 'dark')
[Mouse]::Click($window, -75, 27)
Test-That 'the maximize button enlarges the window' ([Mouse]::IsZoomed($window))
[Mouse]::Click($window, -75, 27)
Test-That 'the same button gives its size back' (-not [Mouse]::IsZoomed($window))
[Mouse]::Click($window, -117, 27)
Test-That 'the minimize button hides the window' ([Mouse]::IsIconic($window))
[Mouse]::ShowWindow($window, 9) | Out-Null
Start-Sleep 1
[Mouse]::Click($window, -33, 27)
Test-That 'the close button ends the program' ($process.WaitForExit(10000))
if (-not $process.HasExited) { $process.Kill() }
if ($failures) { throw "$($failures.Count) checks failed" }
