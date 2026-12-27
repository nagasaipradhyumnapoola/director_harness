/** A choice of a few values that this computer remembers, the same in every
 *  window. */

export type Choice<T extends string> = {
  key: string;
  values: readonly T[];
  usual: T;
  read: (text: string | null) => T;
  now: () => T;
  choose: (value: T) => void;
  /** Tells when it is chosen, here or in another window. */
  on: (f: () => void) => () => void;
};

export function choice<T extends string>(key: string, values: readonly T[], usual: T): Choice<T> {
  const heard = new Set<() => void>();
  const read = (text: string | null) => values.find((v) => v === text) ?? usual;
  return {
    key,
    values,
    usual,
    read,
    now: () => read(typeof localStorage === "undefined" ? null : localStorage.getItem(key)),
    choose: (value) => {
      localStorage.setItem(key, value);
      for (const f of heard) f();
    },
    on: (f) => {
      heard.add(f);
      window.addEventListener("storage", f);
      return () => {
        heard.delete(f);
        window.removeEventListener("storage", f);
      };
    },
  };
}

/** Whose shortcuts come first while the keyboard is in a terminal. */
export const FIRST = choice<"app" | "terminal">("octopus.keys.first", ["app", "terminal"], "app");
/** When what is typed on another machine is shown before it answers. */
export const GUESS = choice<"never" | "slow" | "always">("octopus.terminal.guess", ["never", "slow", "always"], "slow");
/** How a link that stays in the app opens: beside where it was, or as a tab
 *  of the same tile. */
export const LINKS_AS = choice<"tile" | "tab">("octopus.links.as", ["tile", "tab"], "tile");
/** Whether the computer stays awake while agents work. */
export const AWAKE = choice<"never" | "work" | "screen">("octopus.awake", ["never", "work", "screen"], "never");
/** What closing the main window does. */
export const CLOSING = choice<"end" | "stay">("octopus.closing", ["end", "stay"], "end");
/** How chats look. */
export const CHAT_SIZE = choice<"12" | "13" | "14" | "16" | "18">("octopus.chat.size", ["12", "13", "14", "16", "18"], "13");
export const CHAT_WIDTH = choice<"narrow" | "usual" | "full">("octopus.chat.width", ["narrow", "usual", "full"], "usual");
export const CHAT_LETTERS = choice<"app" | "terminal">("octopus.chat.letters", ["app", "terminal"], "app");
/** What chats show of the steps an agent takes. */
export const CHAT_STEPS = choice<"all" | "failed" | "none" | "answers">("octopus.chat.steps", ["all", "failed", "none", "answers"], "all");
export const CHAT_CONTRAST = choice<"usual" | "high">("octopus.chat.contrast", ["usual", "high"], "usual");
