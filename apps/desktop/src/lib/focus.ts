/** What had the keys when each dialog came. */
const before = new WeakMap<Element, Element | null>();

export function openedFrom(dialog: Element, from: Element | null) {
  before.set(dialog, from);
}

/** Where the keys belong now that `dialog` is gone: what it was opened from.
 *  A menu is gone by then, so its button; a dialog that gave way to this one
 *  leads on to where that was opened from. */
export function placeBefore(dialog: Element): HTMLElement | null {
  let el = before.get(dialog) ?? null;
  for (let n = 0; el && n < 8; n++) {
    if (el.isConnected) return el === document.body ? null : (el as HTMLElement);
    const menu: Element | null = el.closest('[role="menu"]');
    const over: Element | null = menu ? null : el.closest('[role="dialog"]');
    el = menu
      ? document.getElementById(menu.getAttribute("aria-labelledby") ?? "")
      : over
        ? (before.get(over) ?? null)
        : null;
  }
  return null;
}

/** Gives the keys back, unless something took them already. */
export function goBack(dialog: Element) {
  const now = document.activeElement;
  if (now && now !== document.body) return;
  placeBefore(dialog)?.focus({ preventScroll: true });
}

/** Whether the user looks at the tile `key`, as far as the app can tell. */
export const looksAt = (key: string): boolean =>
  document.hasFocus() && !!document.querySelector(`[data-tile="${CSS.escape(key)}"]`)?.checkVisibility();
