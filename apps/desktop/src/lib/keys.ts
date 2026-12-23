/** The app's shortcuts. In a terminal most keys are the program's, so there
 *  only those that programs do not use. */
export type AppKey =
  | { do: "palette" }
  | { do: "files" }
  | { do: "new" }
  | { do: "big" }
  | { do: "inbox" }
  | { do: "tile"; n: number };

type Pressed = Pick<KeyboardEvent, "type" | "key" | "code" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey">;

export function appKey(e: Pressed, inTerminal: boolean): AppKey | null {
  if (e.type !== "keydown") return null;
  const mod = e.ctrlKey || e.metaKey;
  const key = e.key.toLowerCase();
  if (e.altKey && !mod && !e.shiftKey && /^Digit[1-9]$/.test(e.code)) return { do: "tile", n: Number(e.code.slice(5)) };
  if (!mod || e.altKey) return null;
  if (e.shiftKey) {
    switch (key) {
      case "p":
        return { do: "palette" };
      case "n":
        return { do: "new" };
      case "m":
        return { do: "big" };
      case "i":
        return { do: "inbox" };
      default:
        return null;
    }
  }
  // Ctrl+K and Ctrl+P edit the line in a shell; the command key does not.
  if (inTerminal && !e.metaKey) return null;
  if (key === "k") return { do: "palette" };
  if (key === "p") return { do: "files" };
  return null;
}
