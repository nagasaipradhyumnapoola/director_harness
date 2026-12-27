// What this browser kept while the app was still called Director (ADR-103):
// every key gets the app's name of now. Loaded before anything reads one.

/** Renames the keys of `store`. A key that is there already is newer and
 *  stays. */
export function renamed(store: Storage) {
  const old = Array.from({ length: store.length }, (_, i) => store.key(i) ?? "").filter((k) => k.startsWith("director."));
  for (const k of old) {
    const to = `octopus.${k.slice("director.".length)}`;
    const v = store.getItem(k);
    if (v !== null && store.getItem(to) === null) store.setItem(to, v);
    store.removeItem(k);
  }
}

try {
  renamed(localStorage);
} catch {
  // No storage, or none that can be written: there is nothing to keep.
}
