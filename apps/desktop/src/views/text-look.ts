import { useEffect, useState } from "react";
import type { Client } from "@/lib/api";
import type { Buffer } from "@/lib/doc";

/** What every other view of a text file gets from the editor. All of them
 *  work on the editor's own text, so saving and conflicts are its matter. */
export type LookProps = {
  client: Client;
  project: string;
  host: string;
  path: string;
  name: string;
  buffer: Buffer;
  /** Tells of each change to the text; what it returns ends that. */
  onText: (f: () => void) => () => void;
  /** Takes the last change back, or makes it again. */
  onUndo: (again: boolean) => void;
  dirty: boolean;
  onOpen?: (path: string) => void;
  onReview?: () => void;
};

/** The text as it is now. With `pause`, only once typing stops for that long. */
export function useText({ buffer, onText }: LookProps, pause = 0): string {
  const [text, setText] = useState(() => buffer.text());
  useEffect(() => {
    let t: ReturnType<typeof setTimeout> | undefined;
    const off = onText(() => {
      clearTimeout(t);
      if (pause) t = setTimeout(() => setText(buffer.text()), pause);
      else setText(buffer.text());
    });
    return () => {
      off();
      clearTimeout(t);
    };
    // The editor gives the same text for as long as this file is shown.
  }, []);
  return text;
}
