import { useCallback, useEffect, useRef, useState } from "react";
import type { Client, Lanes, RunInfo, TerminalInfo } from "./api";
import { type WebTab, onWeb } from "./browser";
import type { ChatHead } from "./chat";
import { type Phone, onComputer } from "./computer";

/** Looks now, and again `ms` after each look ended. Not while the window
 *  cannot be seen. */
export function usePoll(look: () => Promise<unknown>, ms: number, on = true) {
  useEffect(() => {
    if (!on) return;
    let gone = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const again = async (first: boolean) => {
      if (first || !document.hidden) await look().catch(() => {});
      if (!gone) timer = setTimeout(() => void again(false), ms);
    };
    void again(true);
    return () => {
      gone = true;
      clearTimeout(timer);
    };
  }, [look, ms, on]);
}

/** The old value where the new one says the same, so nothing is drawn
 *  again for it. */
export function same<T>(old: T, now: T): T {
  return JSON.stringify(old) === JSON.stringify(now) ? old : now;
}

export const NONE: Lanes = { lanes: [], landings: {} };

export type Work = {
  terminals: TerminalInfo[];
  chats: ChatHead[];
  /** The pages of the built-in browser. */
  pages: WebTab[];
  /** The phones the project shows. */
  phones: Phone[];
  runs: RunInfo[];
  lanes: Lanes;
  /** The first look is over. */
  seen: boolean;
  error: string | null;
  refresh: () => Promise<void>;
};

/** Everybody who works on a project, and their workspaces. */
export function useWork(client: Client, project: string | null): Work {
  const [places, setPlaces] = useState<{ of: string | null; lanes: Lanes }>({ of: null, lanes: NONE });
  const [w, setW] = useState<Omit<Work, "refresh" | "lanes"> & { of: string | null }>({
    of: null,
    terminals: [],
    chats: [],
    pages: [],
    phones: [],
    runs: [],
    seen: false,
    error: null,
  });
  const now = useRef(project);
  now.current = project;
  // Apart from each other: a look at every workspace takes git a while, and
  // who works should not wait for it.
  const who = useCallback(async () => {
    if (!project) return;
    try {
      const [terminals, chats, runs, web, phones] = await Promise.all([
        client.terminals(project),
        client.chats(project),
        client.runs(project),
        client.webTabs(project),
        client.phonesOf(project),
      ]);
      if (now.current !== project) return;
      setW((old) => same(old, { of: project, terminals, chats, pages: web.tabs, phones, runs, seen: true, error: null }));
    } catch (e) {
      const error = (e as Error).message;
      if (now.current === project) setW((old) => (old.of === project ? { ...old, error } : { ...old, error, seen: true }));
    }
  }, [client, project]);
  const where = useCallback(async () => {
    if (!project) return;
    const lanes = await client.lanes(project).catch(() => null);
    if (lanes && now.current === project) setPlaces((old) => same(old, { of: project, lanes }));
  }, [client, project]);
  const refresh = useCallback(async () => {
    await who();
    await where();
  }, [who, where]);
  usePoll(who, 2000, !!project);
  useEffect(() => onWeb(() => void who()), [who]);
  useEffect(() => onComputer(() => void who()), [who]);
  usePoll(where, 3000, !!project);
  // What another project had is not this one's.
  const lanes = places.of === project ? places.lanes : NONE;
  if (w.of !== project) return { terminals: [], chats: [], pages: [], phones: [], runs: [], lanes, seen: false, error: w.error, refresh };
  return { ...w, lanes, refresh };
}

/** Tells when `key` was chosen in another window, or in the settings file. */
export function useChosenElsewhere(key: string, f: () => void) {
  const last = useRef(f);
  last.current = f;
  useEffect(() => {
    const hear = (e: StorageEvent) => e.key === key && last.current();
    window.addEventListener("storage", hear);
    return () => window.removeEventListener("storage", hear);
  }, [key]);
}

/** A value kept in this window's storage. */
export function useStored(key: string, first: string): [string, (v: string) => void] {
  const [v, set] = useState(() => localStorage.getItem(key) ?? first);
  return [
    v,
    (next) => {
      localStorage.setItem(key, next);
      set(next);
    },
  ];
}
