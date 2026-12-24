import type { Client } from "./api";

/** Whether this runs in the desktop app; else it is a page in a browser. */
export const inApp = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** Opens a web page in the user's browser. */
export function openPage(client: Pick<Client, "openLink">, url: string): Promise<unknown> {
  if (inApp) return client.openLink(url);
  window.open(url, "_blank", "noopener,noreferrer");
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
