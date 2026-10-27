$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class HubForegroundReadOnly {
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
}
'@
$handle = [HubForegroundReadOnly]::GetForegroundWindow()
[uint32]$foregroundProcess = 0
[void][HubForegroundReadOnly]::GetWindowThreadProcessId($handle, [ref]$foregroundProcess)
$executable = $null
try { $executable = (Get-Process -Id $foregroundProcess -ErrorAction Stop).Path } catch { }
@{ handle = $handle.ToInt64().ToString(); pid = $foregroundProcess; executable = $executable } | ConvertTo-Json -Compress
