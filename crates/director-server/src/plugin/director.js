// What a plugin's page can ask Director for:
//
//   <script src="director.js"></script>
//   const { found } = await director.files.search("TODO");
//
// Each call is a promise. What the plugin did not say in "may" is refused.
(() => {
  const waiting = new Map();
  let last = 0;
  window.addEventListener("message", (e) => {
    if (e.source !== window.parent || e.data?.director !== "answer") return;
    const w = waiting.get(e.data.id);
    waiting.delete(e.data.id);
    if (!w) return;
    if (typeof e.data.error === "string") w.no(new Error(e.data.error));
    else w.ok(e.data.value);
  });
  const ask = (what, ...args) =>
    new Promise((ok, no) => {
      const id = ++last;
      waiting.set(id, { ok, no });
      window.parent.postMessage({ director: "ask", id, what, args }, "*");
    });
  // The app's shortcuts work here as well.
  window.addEventListener("keydown", (e) => {
    if (!e.isTrusted || !(e.ctrlKey || e.metaKey || e.altKey)) return;
    const { key, code, ctrlKey, metaKey, altKey, shiftKey } = e;
    window.parent.postMessage({ director: "key", key, code, ctrlKey, metaKey, altKey, shiftKey }, "*");
  });
  window.director = Object.freeze({
    /** { id, name } of the project the page is shown for. */
    project: () => ask("project"),
    files: Object.freeze({
      /** [{ name, dir, size }] of a folder; needs "files". */
      list: (path = "") => ask("files.list", path),
      /** The text of a file; needs "files". */
      read: (path) => ask("files.read", path),
      /** { found: [{ path, line, text }], more }; needs "files". */
      search: (text) => ask("files.search", text),
      /** Shows a file in Director, at a line. */
      open: (path, line) => ask("files.open", path, line),
    }),
    agents: Object.freeze({
      /** [{ name, state, task }]; needs "agents". */
      list: () => ask("agents.list"),
      /** Offers the user a new agent with this task. */
      start: (task) => ask("agents.start", task),
    }),
    /** What the page keeps for this project, as JSON, up to 100 KB. */
    store: Object.freeze({
      get: () => ask("store.get"),
      set: (value) => ask("store.set", value),
    }),
  });
})();
