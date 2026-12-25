// Reads and uses other apps through the accessibility of macOS (row O-G04,
// ADR-082), as a script for osascript. A request is one line of JSON, and so
// is its answer.
ObjC.import("AppKit");
ObjC.import("CoreGraphics");
ObjC.import("ApplicationServices");
// Newer than what the bridge knows by itself.
ObjC.bindFunction("CGPreflightScreenCaptureAccess", ["bool", []]);
const SE = Application("System Events");
const REAL = "This works only with the real pointer and keyboard. Say --front for that; the user is asked first.";
const GONE = "It is no longer there. Read the app again.";
const ACCESS =
  "macOS does not allow it yet. In System Settings, Privacy & Security, Accessibility, switch Director on (or the terminal it runs in).";
const SCREEN =
  "macOS does not allow pictures yet. In System Settings, Privacy & Security, Screen Recording, switch Director on (or the terminal it runs in).";
const refuse = (s) => {
  throw { refused: s };
};

const ROLES = {
  AXTextField: "textbox", AXTextArea: "textbox", AXStaticText: "text", AXPopUpButton: "combobox", AXComboBox: "combobox",
  AXCheckBox: "checkbox", AXRadioButton: "radio", AXTabGroup: "tablist", AXMenuItem: "menuitem", AXMenuBarItem: "menuitem",
  AXWebArea: "document", AXIncrementor: "spinbutton",
};
const role = (r) => ROLES[r] || String(r || "unknown").replace(/^AX/, "").toLowerCase();
const CLICKS = ["button", "checkbox", "radio", "combobox", "menuitem", "link", "menubutton", "disclosuretriangle"];
const SETS = ["textbox", "combobox", "slider", "spinbutton"];
const said = (v) => (v === null || v === undefined ? "" : String(v)).trim();
const name = (p) => said(p.title) || said(p.name) || said(p.description) || said(p.accessibilityDescription);

/** The windows on all screens, as the window server knows them. */
function shown() {
  const list = ObjC.castRefToObject($.CGWindowListCopyWindowInfo(0, 0));
  return (ObjC.deepUnwrap(list) || []).filter((w) => w.kCGWindowLayer === 0);
}

function processOf(pid) {
  const p = SE.processes.whose({ unixId: pid });
  if (!p.length) refuse("That app is closed.");
  return p[0];
}

/** The accessible windows of an app with the number each has there. */
function windowsOf(pid, all) {
  const p = processOf(pid);
  const mine = all.filter((w) => w.kCGWindowOwnerPID === pid);
  const out = [];
  const n = p.windows.length;
  for (let i = 0; i < n; i++) {
    const w = p.windows[i];
    const [x, y] = w.position();
    const [width, height] = w.size();
    const b = mine.find((m) => {
      const r = m.kCGWindowBounds;
      return Math.abs(r.X - x) < 2 && Math.abs(r.Y - y) < 2 && Math.abs(r.Width - width) < 2 && Math.abs(r.Height - height) < 2;
    });
    if (b) mine.splice(mine.indexOf(b), 1);
    // One that the window server does not show is minimised.
    out.push({ of: w, id: b ? b.kCGWindowNumber : -1 - i, title: said(w.name()), hidden: !b || !b.kCGWindowIsOnscreen, x, y, width, height });
  }
  return out;
}

function running() {
  // Without this, the list stays what it was at the start.
  $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(0.05));
  const all = $.NSWorkspace.sharedWorkspace.runningApplications;
  const out = [];
  for (let i = 0; i < all.count; i++) {
    const a = all.objectAtIndex(i);
    if (Number(a.activationPolicy) === 0) out.push(a);
  }
  return out;
}
const idOf = (a) => ObjC.unwrap(a.bundleIdentifier) || ObjC.unwrap(a.executableURL ? a.executableURL.path : $("unknown"));
const front = (pid) => Number($.NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier) === pid;

function apps() {
  const all = shown();
  const out = [];
  for (const a of running()) {
    const pid = Number(a.processIdentifier);
    let windows = [];
    try {
      windows = windowsOf(pid, all).map(({ id, title, hidden }, i) => ({ id, title, hidden, front: i === 0 && front(pid) }));
    } catch (e) {
      if (!e.refused) throw e;
    }
    out.push({ id: idOf(a), name: ObjC.unwrap(a.localizedName), pid, windows });
  }
  return out.filter((a) => a.windows.length);
}

function windowAt(q) {
  const all = windowsOf(q.pid, shown());
  let w = all.find((w) => w.id === q.window && (w.id > 0 || w.title === q.title));
  if (!w && q.title) {
    // One that has just come, or was minimised since, has got another number.
    const same = all.filter((w) => w.title === q.title && (w.id < 0 || q.window < 0));
    if (same.length === 1) w = same[0];
  }
  if (!w) refuse("That window is closed.");
  return w;
}

const PARTS = ["role", "subrole", "title", "name", "description", "accessibilityDescription", "value", "enabled", "focused", "selected", "position", "size"];
/** What one element says of itself, each thing alone if it must be. */
function about(e) {
  try {
    const p = e.properties();
    if (p && p.role) return p;
  } catch (_) {
    // Some elements have a thing that cannot be handed over.
  }
  const p = {};
  for (const k of PARTS) {
    try {
      p[k] = e[k]();
    } catch (_) {
      // It has none.
    }
  }
  return p;
}

let trouble = "";
/** Everything of the elements in `e`, with one question where that works. */
function inside(e) {
  try {
    const all = e.uiElements.properties();
    if (all.every((p) => p && p.role)) return all;
  } catch (x) {
    trouble = x.message || String(x);
  }
  let n = 0;
  try {
    n = e.uiElements.length;
  } catch (x) {
    trouble = x.message || String(x);
  }
  const all = [];
  for (let i = 0; i < n; i++) all.push(about(e.uiElements[i]));
  return all;
}

function read(q) {
  const w = windowAt(q);
  const most = q.most || 1500;
  const nodes = [];
  trouble = "";
  let more = 0;
  const add = (p, path) => {
    const r = role(p.role);
    const n = { path, role: r };
    const called = name(p);
    const secret = p.subrole === "AXSecureTextField";
    const value = secret ? "" : said(p.value);
    if (called) n.name = called.slice(0, 400);
    if (value && value !== called && !(["checkbox", "radio"].includes(r))) n.value = value.slice(0, 8000);
    const state = [];
    if (p.enabled === false) state.push("disabled");
    if (p.focused === true) state.push("focused");
    if (secret) state.push("password");
    if (p.selected === true) state.push("selected");
    if (["checkbox", "radio"].includes(r)) {
      if (Number(p.value) === 1) state.push("checked");
      if (Number(p.value) === 2) state.push("mixed");
    }
    if (state.length) n.state = state;
    const acts = [];
    if (CLICKS.includes(r)) acts.push("click");
    if (SETS.includes(r)) acts.push("set");
    if (r === "scrollarea") acts.push("scroll");
    if (acts.length) n.acts = acts;
    nodes.push(n);
  };
  const walk = (e, path) => {
    if (path.length > 60) return;
    inside(e).forEach((p, i) => {
      if (nodes.length >= most) return void more++;
      const at = [...path, i];
      add(p, at);
      walk(e.uiElements[i], at);
    });
  };
  if (q.menus) {
    // Menus are the app's and not the window's: their paths start with -1.
    const bar = processOf(q.pid).menuBars[0];
    inside(bar).forEach((p, i) => {
      // The first is Apple's own, with the computer's switches.
      if (i === 0) return;
      add(p, [-1, i]);
      walk(bar.uiElements[i], [-1, i]);
    });
  } else {
    add({ role: "AXWindow", title: w.title }, []);
    walk(w.of, []);
  }
  // An empty window is one thing, and one that cannot be read another.
  if (nodes.length < 2 && trouble) refuse(`macOS does not let it be read: ${trouble}`);
  return { title: w.title, front: front(q.pid), nodes, more };
}

function at(q) {
  const path = [...q.path];
  let e = path[0] === -1 ? (path.shift(), processOf(q.pid).menuBars[0]) : windowAt(q).of;
  let p;
  try {
    for (const i of path) e = e.uiElements[i];
    p = about(e);
  } catch (_) {
    refuse(GONE);
  }
  if (!p.role) refuse(GONE);
  const r = role(p.role);
  if (path.length && (r !== q.role || (r !== "textbox" && name(p).slice(0, 400) !== (q.name || ""))))
    refuse("Something else is there now. Read the app again.");
  if (p.enabled === false) refuse("It is switched off now.");
  return [e, p];
}

const perform = (e, ...names) => {
  const has = e.actions.name();
  const n = names.find((n) => has.includes(n));
  if (n) e.actions[n].perform();
  return !!n;
};

function toFront(q) {
  if (!q.front) refuse(REAL);
  const a = $.NSRunningApplication.runningApplicationWithProcessIdentifier(q.pid);
  a.activateWithOptions(2);
  for (let i = 0; i < 20 && !front(q.pid); i++) delay(0.05);
  if (!front(q.pid)) refuse("macOS did not let the app come to the front.");
  if (q.window > 0) perform(windowAt(q).of, "AXRaise");
}
const after = (q) => (delay(0.12), { front: front(q.pid) });

function put(e, p, text) {
  const r = role(p.role);
  if ((r === "checkbox" || r === "radio") && (text === "true" || text === "false")) {
    if ((Number(p.value) === 1) !== (text === "true")) perform(e, "AXPress");
    return;
  }
  if (p.role === "AXPopUpButton") {
    perform(e, "AXPress");
    delay(0.2);
    const items = e.menus[0].menuItems;
    const names = items.name();
    const i = names.indexOf(text);
    if (i < 0) {
      perform(e.menus[0], "AXCancel");
      refuse(`There is no such choice. There are: ${names.filter(Boolean).slice(0, 40).join(", ")}`);
    }
    items[i].actions["AXPress"].perform();
    return;
  }
  if (r === "slider" || r === "spinbutton") {
    if (Number.isNaN(Number(text))) refuse("It takes a number.");
    e.value = Number(text);
    return;
  }
  if (r !== "textbox" && r !== "combobox") refuse("Nothing can be put into it.");
  e.value = text;
}

function act(q) {
  const [e, p] = at(q);
  const middle = () => [p.position[0] + p.size[0] / 2, p.position[1] + p.size[1] / 2];
  switch (q.what) {
    case "click":
      if (!perform(e, "AXPress", "AXOpen", "AXConfirm", "AXPick")) {
        toFront(q);
        pointer(middle(), "left");
      }
      break;
    case "right":
      if (!perform(e, "AXShowMenu")) {
        toFront(q);
        pointer(middle(), "right");
      }
      break;
    case "double":
      toFront(q);
      pointer(middle(), "double");
      break;
    case "expand":
    case "collapse":
      if (!perform(e, "AXPress")) refuse("It does not open or close.");
      break;
    case "set":
      put(e, p, q.text || "");
      break;
    case "add":
      put(e, p, said(p.value) + (q.text || ""));
      break;
    case "scroll": {
      const by = q.text || "down";
      const bars = e.scrollBars;
      const flat = by === "left" || by === "right";
      let done = false;
      for (let i = 0; i < bars.length && !done; i++) {
        const [w, h] = bars[i].size();
        if (w > h !== flat) continue;
        const now = Number(bars[i].value());
        bars[i].value = Math.min(1, Math.max(0, now + (by === "down" || by === "right" ? 0.2 : -0.2)));
        done = true;
      }
      if (!done) refuse("It does not scroll.");
      break;
    }
    default:
      refuse("This is not something that can be done with it.");
  }
  return after(q);
}

function pointer([x, y], how, to) {
  const right = how === "right";
  const post = (type, p, clicks) => {
    const e = $.CGEventCreateMouseEvent($(), type, { x: p[0], y: p[1] }, right ? 1 : 0);
    if (clicks) $.CGEventSetIntegerValueField(e, 1, clicks);
    $.CGEventPost(0, e);
    delay(0.03);
  };
  post(5, [x, y]);
  post(right ? 3 : 1, [x, y], 1);
  if (to) for (let i = 1; i <= 12; i++) post(6, [x + ((to[0] - x) * i) / 12, y + ((to[1] - y) * i) / 12]);
  post(right ? 4 : 2, to || [x, y], 1);
  if (how === "double") {
    post(1, [x, y], 2);
    post(2, [x, y], 2);
  }
}

function point(q) {
  toFront(q);
  const w = windowAt(q);
  const spot = (x, y) => {
    if (x < 0 || y < 0 || x >= w.width || y >= w.height) refuse("That is outside of the window.");
    return [w.x + x, w.y + y];
  };
  pointer(spot(q.x, q.y), q.how || "left", q.to_x === undefined || q.to_x === null ? null : spot(q.to_x, q.to_y));
  return after(q);
}

const CODES = {
  enter: 36, return: 36, tab: 48, space: 49, backspace: 51, escape: 53, esc: 53, delete: 117, home: 115, end: 119, pageup: 116,
  pagedown: 121, left: 123, right: 124, down: 125, up: 126, f1: 122, f2: 120, f3: 99, f4: 118, f5: 96, f6: 97, f7: 98, f8: 100,
  f9: 101, f10: 109, f11: 103, f12: 111,
};
const HELD = { cmd: "command down", command: "command down", ctrl: "control down", control: "control down", alt: "option down", option: "option down", shift: "shift down" };

function keys(text) {
  const parts = text.split("+").map((k) => k.trim());
  const last = parts.pop();
  const using = parts.map((k) => HELD[k.toLowerCase()] || refuse(`There is no key ${k}.`));
  const code = CODES[last.toLowerCase()];
  if (code !== undefined) SE.keyCode(code, { using });
  else if ([...last].length === 1) SE.keystroke(last.toLowerCase(), { using });
  else refuse(`There is no key ${last}.`);
}

function picture(q) {
  if (!$.CGPreflightScreenCaptureAccess()) refuse(SCREEN);
  const w = windowAt(q);
  if (w.id < 0) refuse("The window is minimised, so there is no picture of it.");
  const app = Application.currentApplication();
  app.includeStandardAdditions = true;
  const file = app.doShellScript("mktemp -t director-window").trim();
  try {
    app.doShellScript(`/usr/sbin/screencapture -x -o -t png -l ${Number(w.id)} ${file}`);
    const d = $.NSData.dataWithContentsOfFile(file);
    if (!d.js || !Number(d.length)) refuse("macOS gave no picture of the window.");
    return { png: ObjC.unwrap(d.base64EncodedStringWithOptions(0)), width: w.width, height: w.height };
  } finally {
    app.doShellScript(`rm -f ${file}`);
  }
}

function launch(n) {
  if (!n) refuse("Which app?");
  const t = $.NSTask.alloc.init;
  t.launchPath = "/usr/bin/open";
  // As a bundle or by its name, and behind what the user looks at.
  t.arguments = /^[\w-]+(\.[\w-]+)+$/.test(n) ? ["-g", "-b", n] : ["-g", "-a", n];
  t.launch;
  t.waitUntilExit;
  if (Number(t.terminationStatus) !== 0) refuse(`There is no app ${n}.`);
  return {};
}

function answer(q) {
  if (q.do === "launch") return launch(q.name);
  if (!$.AXIsProcessTrusted()) refuse(ACCESS);
  switch (q.do) {
    case "check":
      return { system: "macos", pictures: !!$.CGPreflightScreenCaptureAccess() };
    case "apps":
      return apps();
    case "read":
      return read(q);
    case "act":
      return act(q);
    case "point":
      return point(q);
    case "picture":
      return picture(q);
    case "type":
      toFront(q);
      SE.keystroke(q.text || "");
      return after(q);
    case "keys":
      toFront(q);
      keys(q.keys || "");
      return after(q);
  }
  refuse("This is not something that can be done here.");
}

function run() {
  const input = $.NSFileHandle.fileHandleWithStandardInput;
  const output = $.NSFileHandle.fileHandleWithStandardOutput;
  let rest = $.NSMutableData.data;
  for (;;) {
    const d = input.availableData;
    if (!Number(d.length)) return;
    rest.appendData(d);
    const text = ObjC.unwrap($.NSString.alloc.initWithDataEncoding(rest, $.NSUTF8StringEncoding));
    // Half a letter is no text yet.
    if (text === undefined) continue;
    const lines = text.split("\n");
    rest = $.NSMutableData.data;
    rest.appendData($(lines.pop()).dataUsingEncoding($.NSUTF8StringEncoding));
    for (const line of lines) {
      if (!line.trim()) continue;
      const a = {};
      try {
        const q = JSON.parse(line);
        a.id = q.id;
        a.ok = answer(q);
      } catch (e) {
        const why = e.refused || e.message || String(e);
        a.error = /not allowed assistive|-1719|-25211/.test(why) ? ACCESS : why;
      }
      output.writeData($(`${JSON.stringify(a)}\n`).dataUsingEncoding($.NSUTF8StringEncoding));
    }
  }
}
