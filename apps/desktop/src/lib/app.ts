import type { Client } from "./api";
import { LINKS_KEY, isNear, readLinks, staysHere } from "./browser";

/** Whether this runs in the desktop app; else it is a page in a browser. */
export const inApp = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** Opens a web page in the user's browser. */
export function openPage(client: Pick<Client, "openLink">, url: string): Promise<unknown> {
  if (inApp) return client.openLink(url);
  window.open(url, "_blank", "noopener,noreferrer");
  return Promise.resolve();
}

type Where = { place?: string; machine?: string };
let opener: ((url: string, at: Where) => void) | null = null;
/** Says who opens links in a tile; the grid does while there is one. */
export function setOpener(f: typeof opener) {
  opener = f;
}

/** Whether a link opens in a tile, as the user wants links. */
export const opensHere = (url: string) => !!opener && staysHere(url, readLinks(localStorage.getItem(LINKS_KEY)));

/** Opens a link where the user wants links: in a tile, or in their own
 *  browser. One from a machine with an address of its own is only there. */
export function openLink(client: Pick<Client, "openLink">, url: string, at: Where = {}): Promise<unknown> {
  if (!opener || !opensHere(url)) return openPage(client, url);
  opener(url, isNear(url) ? at : { place: at.place });
  return Promise.resolve();
}

/** Asks the desktop app for something it knows. Only in the app. */
export async function askApp<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(command, args);
}

/** Asks the desktop app for something only it can do. A page in a browser
 *  has nobody to ask, and nothing happens. */
export async function tell(command: string, args?: Record<string, unknown>): Promise<void> {
  if (!inApp) return console.debug(`desktop app: ${command}`, args ?? "");
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke(command, args);
}
