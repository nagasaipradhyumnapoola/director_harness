// Reads and uses other apps through UI Automation (row O-G04, ADR-082). It is
// compiled by the PowerShell of Windows, so it is written in C# 5. A request
// is one line of JSON, and so is its answer.
using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Web.Script.Serialization;
using System.Windows.Automation;

public static class Helper {
  delegate bool Each(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each f, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr h, Each f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int how);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool on);
  [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Box r);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint how);
  [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] static extern bool GetCursorPos(out Dot p);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll", SetLastError = true)] static extern uint SendInput(uint n, Input[] i, int size);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern short VkKeyScan(char c);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int what, out int v, int size);
  [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint how, bool inherit, uint pid);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool QueryFullProcessImageName(IntPtr h, uint how, StringBuilder s, ref uint n);

  struct Box { public int L, T, R, B; }
  struct Dot { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] struct Mouse { public int X, Y; public uint Data, Flags, Time; public IntPtr Extra; }
  [StructLayout(LayoutKind.Sequential)] struct Key { public ushort Code, Scan; public uint Flags, Time; public IntPtr Extra; }
  [StructLayout(LayoutKind.Explicit)] struct Either { [FieldOffset(0)] public Mouse M; [FieldOffset(0)] public Key K; }
  [StructLayout(LayoutKind.Sequential)] struct Input { public uint Type; public Either Of; }

  class Refused : Exception { public Refused(string s) : base(s) {} }

  static readonly JavaScriptSerializer json = new JavaScriptSerializer { MaxJsonLength = int.MaxValue, RecursionLimit = 64 };

  public static void Run() {
    SetProcessDPIAware();
    var i = new StreamReader(Console.OpenStandardInput(), new UTF8Encoding(false));
    var o = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)) { AutoFlush = true };
    string line;
    while ((line = i.ReadLine()) != null) {
      if (line.Trim().Length == 0) continue;
      var a = new Dictionary<string, object>();
      try {
        var q = json.Deserialize<Dictionary<string, object>>(line);
        a["id"] = q["id"];
        a["ok"] = Do(q);
      } catch (Refused e) { a["error"] = e.Message;
      } catch (ElementNotAvailableException) { a["error"] = GONE;
      } catch (ElementNotEnabledException) { a["error"] = "It is switched off now.";
      } catch (Exception e) { a["error"] = e.Message; }
      o.WriteLine(json.Serialize(a));
    }
  }

  const string GONE = "It is no longer there. Read the app again.";

  static string Text(IDictionary<string, object> q, string k) { object v; return q.TryGetValue(k, out v) && v != null ? v.ToString() : null; }
  static bool Yes(IDictionary<string, object> q, string k) { object v; return q.TryGetValue(k, out v) && v is bool && (bool)v; }
  static double Number(IDictionary<string, object> q, string k) { return Convert.ToDouble(q[k], System.Globalization.CultureInfo.InvariantCulture); }

  static object Do(Dictionary<string, object> q) {
    switch (Text(q, "do")) {
      case "check": return new Dictionary<string, object> { { "system", "windows" } };
      case "apps": return Apps();
      case "launch": return Launch(Text(q, "name"));
    }
    var h = Window(q);
    switch (Text(q, "do")) {
      case "read": return Read(h, q);
      case "act": return Act(h, q);
      case "type": Front(h, q); Type(Text(q, "text") ?? ""); return After(h);
      case "keys": Front(h, q); Press(Text(q, "keys") ?? ""); return After(h);
      case "point": return Point(h, q);
      case "picture": return Picture(h);
    }
    throw new Refused("This is not something that can be done here.");
  }

  static object After(IntPtr h) { return new Dictionary<string, object> { { "front", IsFront(h) } }; }

  // --- apps and their windows

  static string Exe(uint pid) {
    var p = OpenProcess(0x1000, false, pid);
    if (p == IntPtr.Zero) return null;
    try {
      var s = new StringBuilder(2000); uint n = 2000;
      return QueryFullProcessImageName(p, 0, s, ref n) ? s.ToString() : null;
    } finally { CloseHandle(p); }
  }

  static string Title(IntPtr h) { var s = new StringBuilder(500); GetWindowText(h, s, 500); return s.ToString(); }
  static string Class(IntPtr h) { var s = new StringBuilder(200); GetClassName(h, s, 200); return s.ToString(); }

  /// Whose window it is. An app from the Store is inside a frame of Windows.
  static uint Owner(IntPtr h) {
    uint pid; GetWindowThreadProcessId(h, out pid);
    if (Class(h) != "ApplicationFrameWindow") return pid;
    uint inside = 0, frame = pid;
    EnumChildWindows(h, (c, l) => {
      uint p; GetWindowThreadProcessId(c, out p);
      if (p == frame) return true;
      inside = p; return false;
    }, IntPtr.Zero);
    return inside == 0 ? pid : inside;
  }

  static List<IntPtr> Windows() {
    var all = new List<IntPtr>();
    EnumWindows((h, l) => {
      int cloaked = 0;
      if (!IsWindowVisible(h) || Title(h).Length == 0) return true;
      DwmGetWindowAttribute(h, 14, out cloaked, 4);
      if (cloaked == 0 && Class(h) != "Progman") all.Add(h);
      return true;
    }, IntPtr.Zero);
    return all;
  }

  static object Apps() {
    var of = new Dictionary<uint, Dictionary<string, object>>();
    var order = new List<object>();
    foreach (var h in Windows()) {
      var pid = Owner(h);
      Dictionary<string, object> a;
      if (!of.TryGetValue(pid, out a)) {
        var exe = Exe(pid);
        if (exe == null) continue;
        var name = Path.GetFileNameWithoutExtension(exe);
        try {
          var said = FileVersionInfo.GetVersionInfo(exe).FileDescription;
          if (!string.IsNullOrWhiteSpace(said)) name = said.Trim();
        } catch (Exception) { }
        a = new Dictionary<string, object> { { "id", exe }, { "name", name }, { "pid", pid }, { "windows", new List<object>() } };
        of[pid] = a; order.Add(a);
      }
      ((List<object>)a["windows"]).Add(new Dictionary<string, object> {
        { "id", h.ToInt64() }, { "title", Title(h) }, { "hidden", IsIconic(h) }, { "front", IsFront(h) } });
    }
    return order;
  }

  /// The window that was asked for, which must be that program's.
  static IntPtr Window(IDictionary<string, object> q) {
    var h = new IntPtr(Convert.ToInt64(q["window"]));
    if (!IsWindow(h) || Owner(h) != Convert.ToUInt32(q["pid"])) throw new Refused("That window is closed.");
    return h;
  }

  static object Launch(string name) {
    if (string.IsNullOrWhiteSpace(name)) throw new Refused("Which app?");
    using (var p = Process.Start(new ProcessStartInfo(name) { UseShellExecute = true, WindowStyle = ProcessWindowStyle.Minimized })) { }
    return new Dictionary<string, object>();
  }

  // --- reading

  static readonly AutomationProperty[] KEPT = {
    AutomationElement.NameProperty, AutomationElement.ControlTypeProperty, AutomationElement.IsEnabledProperty,
    AutomationElement.IsPasswordProperty, AutomationElement.HasKeyboardFocusProperty, AutomationElement.BoundingRectangleProperty,
    AutomationElement.IsOffscreenProperty, AutomationElement.HelpTextProperty, AutomationElement.AutomationIdProperty,
    AutomationElement.IsInvokePatternAvailableProperty, AutomationElement.IsTogglePatternAvailableProperty,
    AutomationElement.IsSelectionItemPatternAvailableProperty, AutomationElement.IsExpandCollapsePatternAvailableProperty,
    AutomationElement.IsValuePatternAvailableProperty, AutomationElement.IsRangeValuePatternAvailableProperty,
    AutomationElement.IsTextPatternAvailableProperty, AutomationElement.IsScrollPatternAvailableProperty,
    AutomationElement.IsScrollItemPatternAvailableProperty,
    ValuePattern.ValueProperty, ValuePattern.IsReadOnlyProperty, RangeValuePattern.ValueProperty,
    TogglePattern.ToggleStateProperty, SelectionItemPattern.IsSelectedProperty, ExpandCollapsePattern.ExpandCollapseStateProperty,
  };

  /// A whole tree in one question, which is a hundred times faster than one
  /// for each element.
  static AutomationElement Tree(AutomationElement e) {
    var c = new CacheRequest { TreeScope = TreeScope.Element | TreeScope.Subtree, TreeFilter = Automation.ControlViewCondition, AutomationElementMode = AutomationElementMode.Full };
    foreach (var p in KEPT) c.Add(p);
    return e.GetUpdatedCache(c);
  }

  static object Kept(AutomationElement e, AutomationProperty p) {
    var v = e.GetCachedPropertyValue(p, true);
    return v == AutomationElement.NotSupported ? null : v;
  }
  static bool Has(AutomationElement e, AutomationProperty p) { return Equals(Kept(e, p), true); }

  static string Role(AutomationElement e) {
    var t = Kept(e, AutomationElement.ControlTypeProperty) as ControlType;
    var n = t == null ? "custom" : t.ProgrammaticName.Replace("ControlType.", "").ToLowerInvariant();
    switch (n) {
      case "edit": return "textbox";
      case "hyperlink": return "link";
      case "radiobutton": return "radio";
      case "tabitem": return "tab";
      case "tab": return "tablist";
      case "dataitem": return "row";
      default: return n;
    }
  }

  static string Short(string s, int n) { return s == null ? null : s.Length > n ? s.Substring(0, n) + "…" : s; }

  static string Value(AutomationElement e) {
    if (Has(e, AutomationElement.IsPasswordProperty)) return null;
    var v = Kept(e, ValuePattern.ValueProperty) as string;
    if (!string.IsNullOrEmpty(v)) return v;
    if (Has(e, AutomationElement.IsRangeValuePatternAvailableProperty)) return Convert.ToString(Kept(e, RangeValuePattern.ValueProperty), System.Globalization.CultureInfo.InvariantCulture);
    var role = Role(e);
    if ((role == "textbox" || role == "document") && Has(e, AutomationElement.IsTextPatternAvailableProperty)) {
      object p;
      if (e.TryGetCurrentPattern(TextPattern.Pattern, out p)) return ((TextPattern)p).DocumentRange.GetText(8000);
    }
    return null;
  }

  static object Read(IntPtr h, IDictionary<string, object> q) {
    var most = q.ContainsKey("most") ? Convert.ToInt32(q["most"]) : 1500;
    var top = Tree(AutomationElement.FromHandle(h));
    var nodes = new List<object>();
    var more = 0;
    Walk(top, new List<int>(), nodes, most, ref more);
    return new Dictionary<string, object> { { "title", Title(h) }, { "front", IsFront(h) }, { "nodes", nodes }, { "more", more } };
  }

  static void Walk(AutomationElement e, List<int> path, List<object> nodes, int most, ref int more) {
    if (path.Count > 60) return;
    if (nodes.Count >= most) { more++; } else {
      var state = new List<string>();
      if (!Has(e, AutomationElement.IsEnabledProperty)) state.Add("disabled");
      if (Has(e, AutomationElement.HasKeyboardFocusProperty)) state.Add("focused");
      if (Has(e, AutomationElement.IsPasswordProperty)) state.Add("password");
      if (Has(e, AutomationElement.IsOffscreenProperty)) state.Add("out of view");
      if (Has(e, AutomationElement.IsTogglePatternAvailableProperty)) {
        var t = Kept(e, TogglePattern.ToggleStateProperty);
        if (Equals(t, ToggleState.On)) state.Add("checked"); else if (Equals(t, ToggleState.Indeterminate)) state.Add("mixed");
      }
      if (Equals(Kept(e, SelectionItemPattern.IsSelectedProperty), true)) state.Add("selected");
      var acts = new List<string>();
      if (Has(e, AutomationElement.IsInvokePatternAvailableProperty) || Has(e, AutomationElement.IsTogglePatternAvailableProperty) || Has(e, AutomationElement.IsSelectionItemPatternAvailableProperty)) acts.Add("click");
      if (Has(e, AutomationElement.IsExpandCollapsePatternAvailableProperty)) {
        var x = Kept(e, ExpandCollapsePattern.ExpandCollapseStateProperty);
        if (Equals(x, ExpandCollapseState.Expanded)) { state.Add("open"); acts.Add("collapse"); }
        else if (Equals(x, ExpandCollapseState.Collapsed) || Equals(x, ExpandCollapseState.PartiallyExpanded)) { state.Add("closed"); acts.Add("expand"); }
      }
      if ((Has(e, AutomationElement.IsValuePatternAvailableProperty) && !Equals(Kept(e, ValuePattern.IsReadOnlyProperty), true)) || Has(e, AutomationElement.IsRangeValuePatternAvailableProperty)) acts.Add("set");
      if (Has(e, AutomationElement.IsScrollPatternAvailableProperty)) acts.Add("scroll");
      var n = new Dictionary<string, object> { { "path", path.ToArray() }, { "role", Role(e) } };
      var name = Kept(e, AutomationElement.NameProperty) as string;
      if (string.IsNullOrWhiteSpace(name)) name = Kept(e, AutomationElement.HelpTextProperty) as string;
      if (!string.IsNullOrWhiteSpace(name)) n["name"] = Short(name.Trim(), 400);
      var value = Value(e);
      if (!string.IsNullOrEmpty(value) && value != name) n["value"] = Short(value, 8000);
      if (state.Count > 0) n["state"] = state;
      if (acts.Count > 0) n["acts"] = acts;
      nodes.Add(n);
    }
    var i = 0;
    foreach (AutomationElement c in e.CachedChildren) {
      path.Add(i++);
      Walk(c, path, nodes, most, ref more);
      path.RemoveAt(path.Count - 1);
    }
  }

  // --- acting

  /// What was read at this path, if it is still the same thing.
  static AutomationElement At(IntPtr h, IDictionary<string, object> q) {
    var e = Tree(AutomationElement.FromHandle(h));
    foreach (var n in (IEnumerable)q["path"]) {
      var i = Convert.ToInt32(n);
      if (i >= e.CachedChildren.Count) throw new Refused(GONE);
      e = e.CachedChildren[i];
    }
    var name = Kept(e, AutomationElement.NameProperty) as string;
    if (string.IsNullOrWhiteSpace(name)) name = Kept(e, AutomationElement.HelpTextProperty) as string;
    name = string.IsNullOrWhiteSpace(name) ? null : Short(name.Trim(), 400);
    var role = Role(e);
    // What a text field is called may be what is typed into it.
    var same = role == Text(q, "role") && (name == Text(q, "name") || role == "textbox" || role == "document");
    if (!same) throw new Refused("Something else is there now. Read the app again.");
    if (!Has(e, AutomationElement.IsEnabledProperty)) throw new Refused("It is switched off now.");
    return e;
  }

  /// Does it without waiting longer than a moment: a button that opens a
  /// dialog may not answer before the dialog is closed.
  static void Briefly(Action a) {
    Exception wrong = null;
    var t = new Thread(() => { try { a(); } catch (Exception e) { wrong = e; } }) { IsBackground = true };
    t.SetApartmentState(ApartmentState.MTA);
    t.Start();
    if (t.Join(1500) && wrong != null) throw wrong;
  }

  static T Pattern<T>(AutomationElement e, AutomationPattern p) where T : class {
    object v; return e.TryGetCurrentPattern(p, out v) ? v as T : null;
  }

  const string REAL = "This works only with the real pointer and keyboard. Say --front for that; the user is asked first.";

  static object Act(IntPtr h, IDictionary<string, object> q) {
    var e = At(h, q);
    var what = Text(q, "what");
    if (what == "click") {
      var i = Pattern<InvokePattern>(e, InvokePattern.Pattern);
      var t = Pattern<TogglePattern>(e, TogglePattern.Pattern);
      var s = Pattern<SelectionItemPattern>(e, SelectionItemPattern.Pattern);
      var x = Pattern<ExpandCollapsePattern>(e, ExpandCollapsePattern.Pattern);
      if (i != null) Briefly(i.Invoke);
      else if (t != null) Briefly(t.Toggle);
      else if (s != null) Briefly(s.Select);
      else if (x != null) Briefly(() => { if (x.Current.ExpandCollapseState == ExpandCollapseState.Expanded) x.Collapse(); else x.Expand(); });
      else { Front(h, q); Click(Middle(e), "left", null); }
    } else if (what == "right" || what == "double") {
      Front(h, q); Click(Middle(e), what, null);
    } else if (what == "expand" || what == "collapse") {
      var x = Pattern<ExpandCollapsePattern>(e, ExpandCollapsePattern.Pattern);
      if (x == null) throw new Refused("It does not open or close.");
      Briefly(() => { if (what == "expand") x.Expand(); else x.Collapse(); });
    } else if (what == "set") {
      Set(e, Text(q, "text") ?? "");
    } else if (what == "add") {
      var v = Pattern<ValuePattern>(e, ValuePattern.Pattern);
      if (v != null && !v.Current.IsReadOnly) v.SetValue(v.Current.Value + Text(q, "text"));
      else { Front(h, q); e.SetFocus(); Type(Text(q, "text") ?? ""); }
    } else if (what == "scroll") {
      var s = Pattern<ScrollPattern>(e, ScrollPattern.Pattern);
      var i = Pattern<ScrollItemPattern>(e, ScrollItemPattern.Pattern);
      var by = Text(q, "text") ?? "down";
      if (s != null) {
        var on = by == "down" || by == "right" ? ScrollAmount.LargeIncrement : ScrollAmount.LargeDecrement;
        if (by == "left" || by == "right") s.Scroll(on, ScrollAmount.NoAmount); else s.Scroll(ScrollAmount.NoAmount, on);
      } else if (i != null) i.ScrollIntoView();
      else throw new Refused("It does not scroll.");
    } else throw new Refused("This is not something that can be done with it.");
    Thread.Sleep(120);
    return After(h);
  }

  static void Set(AutomationElement e, string text) {
    var t = Pattern<TogglePattern>(e, TogglePattern.Pattern);
    if (t != null && (text == "true" || text == "false")) {
      var on = text == "true" ? ToggleState.On : ToggleState.Off;
      for (var n = 0; n < 3 && t.Current.ToggleState != on; n++) t.Toggle();
      return;
    }
    var v = Pattern<ValuePattern>(e, ValuePattern.Pattern);
    if (v != null && !v.Current.IsReadOnly) { v.SetValue(text); return; }
    var r = Pattern<RangeValuePattern>(e, RangeValuePattern.Pattern);
    double d;
    if (r != null && double.TryParse(text, System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out d)) { r.SetValue(d); return; }
    // A list to choose from has its choices once it is open.
    var x = Pattern<ExpandCollapsePattern>(e, ExpandCollapsePattern.Pattern);
    if (x != null) {
      x.Expand();
      try {
        var names = new List<string>();
        foreach (AutomationElement c in e.FindAll(TreeScope.Descendants, new PropertyCondition(AutomationElement.IsSelectionItemPatternAvailableProperty, true))) {
          if (c.Current.Name == text) { Pattern<SelectionItemPattern>(c, SelectionItemPattern.Pattern).Select(); return; }
          if (names.Count < 40) names.Add(c.Current.Name);
        }
        throw new Refused("There is no such choice. There are: " + string.Join(", ", names.ToArray()));
      } finally { try { x.Collapse(); } catch (InvalidOperationException) { } }
    }
    throw new Refused("Nothing can be put into it.");
  }

  // --- the real pointer and keyboard, only when the user agreed

  static bool IsFront(IntPtr h) { return GetForegroundWindow() == h; }

  static void Front(IntPtr h, IDictionary<string, object> q) {
    if (!Yes(q, "front")) throw new Refused(REAL);
    if (IsIconic(h)) ShowWindow(h, 9);
    for (var n = 0; n < 10 && !IsFront(h); n++) {
      uint p; var other = GetWindowThreadProcessId(GetForegroundWindow(), out p); var me = GetCurrentThreadId();
      AttachThreadInput(me, other, true);
      SetForegroundWindow(h);
      AttachThreadInput(me, other, false);
      Thread.Sleep(60);
    }
    if (!IsFront(h)) throw new Refused("Windows did not let its window come to the front.");
  }

  static Dot Middle(AutomationElement e) {
    var r = e.Current.BoundingRectangle;
    if (r.IsEmpty || e.Current.IsOffscreen) throw new Refused("It is out of view. Scroll to it first.");
    return new Dot { X = (int)(r.X + r.Width / 2), Y = (int)(r.Y + r.Height / 2) };
  }

  static object Point(IntPtr h, IDictionary<string, object> q) {
    Front(h, q);
    Box b; GetWindowRect(h, out b);
    Func<string, string, Dot> at = (x, y) => {
      var p = new Dot { X = b.L + (int)Number(q, x), Y = b.T + (int)Number(q, y) };
      if (p.X < b.L || p.Y < b.T || p.X >= b.R || p.Y >= b.B) throw new Refused("That is outside of the window.");
      return p;
    };
    Dot? to = null;
    if (q.ContainsKey("to_x") && q["to_x"] != null) to = at("to_x", "to_y");
    Click(at("x", "y"), Text(q, "how") ?? "left", to);
    Thread.Sleep(120);
    return After(h);
  }

  static void Send(params Input[] i) {
    if (SendInput((uint)i.Length, i, Marshal.SizeOf(typeof(Input))) != i.Length) throw new Refused("Windows did not take the input. An app that runs as administrator takes none.");
  }
  static Input Button(uint flags) { return new Input { Type = 0, Of = new Either { M = new Mouse { Flags = flags } } }; }

  static void Click(Dot p, string how, Dot? to) {
    Dot was; GetCursorPos(out was);
    try {
      SetCursorPos(p.X, p.Y); Thread.Sleep(30);
      uint down = how == "right" ? 8u : 2u, up = how == "right" ? 16u : 4u;
      Send(Button(down));
      if (to != null) for (var n = 1; n <= 12; n++) { SetCursorPos(p.X + (to.Value.X - p.X) * n / 12, p.Y + (to.Value.Y - p.Y) * n / 12); Thread.Sleep(15); }
      Send(Button(up));
      if (how == "double") { Thread.Sleep(40); Send(Button(down), Button(up)); }
      Thread.Sleep(40);
    } finally { SetCursorPos(was.X, was.Y); }
  }

  static Input One(ushort code, char c, uint flags) { return new Input { Type = 1, Of = new Either { K = new Key { Code = code, Scan = c, Flags = flags } } }; }

  static void Type(string text) {
    foreach (var c in text.Replace("\r\n", "\n")) {
      if (c == '\n') Send(One(13, '\0', 0), One(13, '\0', 2)); else Send(One(0, c, 4), One(0, c, 6));
      Thread.Sleep(4);
    }
  }

  static readonly Dictionary<string, ushort> KEYS = new Dictionary<string, ushort>(StringComparer.OrdinalIgnoreCase) {
    { "ctrl", 17 }, { "control", 17 }, { "alt", 18 }, { "shift", 16 }, { "enter", 13 }, { "return", 13 }, { "tab", 9 }, { "escape", 27 }, { "esc", 27 },
    { "space", 32 }, { "backspace", 8 }, { "delete", 46 }, { "insert", 45 }, { "home", 36 }, { "end", 35 }, { "pageup", 33 }, { "pagedown", 34 },
    { "left", 37 }, { "up", 38 }, { "right", 39 }, { "down", 40 },
  };

  static void Press(string keys) {
    var codes = new List<ushort>();
    foreach (var k in keys.Split('+')) {
      ushort v; int f;
      if (KEYS.TryGetValue(k.Trim(), out v)) codes.Add(v);
      else if (k.Length > 1 && (k[0] == 'F' || k[0] == 'f') && int.TryParse(k.Substring(1), out f) && f >= 1 && f <= 24) codes.Add((ushort)(111 + f));
      else if (k.Length == 1) { var s = VkKeyScan(k[0]); if (s == -1) throw new Refused("There is no key " + k + "."); codes.Add((ushort)(s & 0xff)); }
      else throw new Refused("There is no key " + k + ".");
    }
    foreach (var c in codes) Send(One(c, '\0', Far(c)));
    codes.Reverse();
    foreach (var c in codes) Send(One(c, '\0', Far(c) | 2));
    Thread.Sleep(80);
  }
  /// The keys that a keyboard without a number block lacks.
  static uint Far(ushort c) { return (c >= 33 && c <= 40) || c == 45 || c == 46 ? 1u : 0u; }

  // --- a picture of one window, also when others cover it

  static object Picture(IntPtr h) {
    if (IsIconic(h)) throw new Refused("The window is minimised, so there is no picture of it.");
    Box b; GetWindowRect(h, out b);
    int w = b.R - b.L, t = b.B - b.T;
    if (w <= 0 || t <= 0) throw new Refused("The window has no size.");
    using (var p = new Bitmap(w, t, PixelFormat.Format32bppRgb)) {
      using (var g = Graphics.FromImage(p)) {
        var dc = g.GetHdc();
        var done = PrintWindow(h, dc, 2);
        g.ReleaseHdc(dc);
        if (!done) throw new Refused("The app did not draw its window.");
      }
      using (var m = new MemoryStream()) {
        p.Save(m, ImageFormat.Png);
        return new Dictionary<string, object> { { "png", Convert.ToBase64String(m.ToArray()) }, { "width", w }, { "height", t } };
      }
    }
  }
}
