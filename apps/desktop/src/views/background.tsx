import { useEffect, useSyncExternalStore } from "react";
import type { Client } from "@/lib/api";
import { tell } from "@/lib/app";
import { AWAKE, CLOSING } from "@/lib/choice";

/** How often it is looked whether an agent works. */
const LOOK = 20_000;

/** What the desktop app does while nobody looks at it: it keeps the computer
 *  awake while agents work, and stays when its window is closed. */
export function Background({ client }: { client: Client }) {
  const awake = useSyncExternalStore(AWAKE.on, AWAKE.now);
  const closing = useSyncExternalStore(CLOSING.on, CLOSING.now);

  useEffect(() => {
    const words = {
      open: "Open Director",
      end: "End Director",
      note: "Agents go on. Director is still here.",
    };
    void tell("closing_stays", { on: closing === "stay", words }).catch(() => {});
  }, [closing]);

  useEffect(() => {
    const say = (on: boolean) => void tell("awake", { on, screen: awake === "screen" }).catch(() => {});
    if (awake === "never") return say(false);
    let gone = false;
    const look = () =>
      client.agentsNow().then(
        (all) => !gone && say(all.some((a) => a.state === "working")),
        // Nobody knows, so it is left as it is.
        () => {},
      );
    void look();
    const t = setInterval(look, LOOK);
    return () => {
      gone = true;
      clearInterval(t);
    };
  }, [client, awake]);
  return null;
}
