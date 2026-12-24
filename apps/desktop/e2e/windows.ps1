# The visible windows of one process, closing one as its X does, or moving it:
# windows.ps1 <process> list|close|place [title]
param([int]$Id, [string]$What, [string]$Title)
Add-Type @'
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class W {
  public delegate bool F(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(F f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int c, uint f);
  public struct R { public int l, t, r, b; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  public static List<KeyValuePair<IntPtr,string>> Of(uint pid) {
    var o = new List<KeyValuePair<IntPtr,string>>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsWindowVisible(h)) { var s = new StringBuilder(300); GetWindowText(h, s, 300); if (s.Length > 0) o.Add(new KeyValuePair<IntPtr,string>(h, s.ToString())); }
      return true; }, IntPtr.Zero);
    return o; }
}
'@
foreach ($w in [W]::Of($Id)) {
  $r = New-Object W+R
  [void][W]::GetWindowRect($w.Key, [ref]$r)
  if ($What -eq 'list') { "$($w.Value) | $($r.l),$($r.t) $($r.r - $r.l)x$($r.b - $r.t)" }
  elseif ($w.Value -eq $Title) {
    if ($What -eq 'close') { [void][W]::PostMessage($w.Key, 0x10, [IntPtr]::Zero, [IntPtr]::Zero); 'closed' }
    if ($What -eq 'place') { [void][W]::SetWindowPos($w.Key, [IntPtr]::Zero, 140, 90, 1010, 640, 0x14); 'placed' }
  }
}
