/** Whether this runs in the desktop app; else it is a page in a browser. */
export const inApp = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** Asks the desktop app for something only it can do. A page in a browser
 *  has nobody to ask, and nothing happens. */
export async function tell(command: string, args?: Record<string, unknown>): Promise<void> {
  if (!inApp) return console.debug(`desktop app: ${command}`, args ?? "");
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke(command, args);
}
