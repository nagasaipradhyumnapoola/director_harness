(x, y) => {
  // What somebody pointed at, through open shadow roots.
  let e = document.elementFromPoint(x, y);
  while (e && e.shadowRoot) {
    const inner = e.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === e) break;
    e = inner;
  }
  if (!e) return null;
  const cut = (s, n) => (s.length > n ? `${s.slice(0, n)}…` : s);
  // A password is nobody's business but the page's.
  const html = (n, most) => {
    const c = n.cloneNode(true);
    for (const i of [c, ...c.querySelectorAll("input")]) {
      if (i.tagName === "INPUT" && (i.type === "password" || i.type === "hidden")) i.removeAttribute("value");
    }
    return cut(c.outerHTML, most);
  };
  const path = (n) => {
    const out = [];
    for (let i = n; i && i.nodeType === 1 && out.length < 6; i = i.parentElement) {
      if (i.id && document.querySelectorAll(`#${CSS.escape(i.id)}`).length === 1) {
        out.unshift(`#${CSS.escape(i.id)}`);
        break;
      }
      const same = i.parentElement ? [...i.parentElement.children].filter((c) => c.tagName === i.tagName) : [];
      out.unshift(i.tagName.toLowerCase() + (same.length > 1 ? `:nth-of-type(${same.indexOf(i) + 1})` : ""));
    }
    return out.join(" > ");
  };
  const look = getComputedStyle(e);
  const css = {};
  for (const k of [
    "display", "position", "width", "height", "margin", "padding", "color", "background-color", "background-image",
    "border", "border-radius", "box-shadow", "font-family", "font-size", "font-weight", "line-height", "text-align",
    "opacity", "gap", "flex-direction", "align-items", "justify-content", "grid-template-columns", "overflow", "z-index",
  ]) {
    const v = look.getPropertyValue(k);
    if (v && !["none", "normal", "auto", "0px", "rgba(0, 0, 0, 0)", "static", "visible"].includes(v)) css[k] = cut(v, 200);
  }
  // Frameworks note where a thing was written while a page is developed.
  let source = null;
  let component = null;
  for (let i = e; i && !source; i = i.parentElement) {
    const d = i.dataset ?? {};
    const said = d.source ?? d.sourceFile ?? d.inspectorRelativePath ?? d.vInspector ?? i.__svelte_meta?.loc?.file ?? i.__vueParentComponent?.type?.__file;
    if (said) source = d.inspectorLine ? `${said}:${d.inspectorLine}` : i.__svelte_meta?.loc ? `${said}:${i.__svelte_meta.loc.line + 1}` : String(said);
    const key = Object.keys(i).find((k) => k.startsWith("__reactFiber$"));
    for (let f = key && i[key]; f && !(source && component); f = f.return) {
      const s = f._debugSource;
      if (s && !source) source = `${s.fileName}:${s.lineNumber}`;
      const t = f.type;
      if (!component && typeof t === "function") component = t.displayName ?? t.name ?? null;
    }
  }
  const r = e.getBoundingClientRect();
  return {
    tag: e.tagName.toLowerCase(),
    text: cut((e.innerText ?? e.textContent ?? "").trim().replace(/\s+/g, " "), 200),
    selector: path(e),
    html: html(e, 4000),
    around: e.parentElement && e.parentElement !== document.documentElement ? cut(html(e.parentElement.cloneNode(false), 600), 600) : null,
    css,
    source: source && cut(source, 400),
    component: component && cut(component, 100),
    box: [r.x, r.y, r.width, r.height],
    url: location.href,
  };
}
