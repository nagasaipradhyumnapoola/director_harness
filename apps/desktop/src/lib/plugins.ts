import { useSyncExternalStore } from "react";
import type { Client, Project } from "./api";
import { chord } from "./keys";
import { type Named, fromPlugins, read } from "./theme";

/** Views, commands and themes that others wrote (row O-J05). A plugin's
 *  page is shown in a frame with an origin of its own and asks for what it
 *  needs; it gets what the user agreed to when they installed it. */

export type May = "files" | "agents";
export type PluginView = { id: string; name: string; page: string };
export type PluginCommand = { name: string; task?: string; run?: string };
export type Manifest = {
  id: string;
  name: string;
  version: string;
  description: string;
  publisher: string;
  views: PluginView[];
  commands: PluginCommand[];
  themes: string[];
  may: May[];
};
export type Origin = { from: string; commit?: string; catalog?: string; digest: string };
/** A plugin as a catalog lists it: a Git repository of somebody's choice. */
export type Listed = {
  id: string;
  name: string;
  description: string;
  publisher: string;
  categories: string[];
  source: { url?: string; folder?: string };
  releases: { version: string; commit: string; digest: string }[];
};
export type Catalog = {
  url: string;
  at: string;
  name: string;
  commit: string;
  /** When it was read last, in seconds since 1970. */
  read: number;
  failed?: string;
  plugins: Listed[];
  /** Entries that cannot be used, and why. */
  skipped: string[];
};
export type Newer = "off" | "say" | "install";
export type Catalogs = {
  catalogs: Catalog[];
  updates: { id: string; name: string; now: string; next: string; catalog: string }[];
  newer: Newer;
};
export type Plugin = Origin & {
  id: string;
  on: boolean;
  manifest?: Manifest;
  /** The version one can go back to. */
  before?: string;
  broken?: string;
  /** For the address of its pages, while it is on. */
  key: string | null;
  looks: { file: string; text: string }[];
};
export type LookedAt = Manifest & Origin & { now?: string; same: boolean; more: May[] };

export const MAY: Record<May, string> = {
  files: "Read the project's files",
  agents: "See the project's agents and their tasks",
};

/** What the catalogs list that fits the words, each plugin once: the first
 *  catalog that lists it is where it is installed from. */
export function found(catalogs: Catalog[], words: string, only: string): { plugin: Listed; catalog: Catalog }[] {
  const all = words.toLowerCase().split(/\s+/).filter(Boolean);
  const seen = new Set<string>();
  return catalogs.flatMap((catalog) =>
    catalog.plugins.flatMap((plugin) => {
      if (seen.has(plugin.id)) return [];
      if (only && catalog.url !== only) return [];
      seen.add(plugin.id);
      const text = [plugin.id, plugin.name, plugin.description, plugin.publisher, ...plugin.categories].join(" ").toLowerCase();
      return all.every((w) => text.includes(w)) ? [{ plugin, catalog }] : [];
    }),
  );
}

let all: Plugin[] = [];
const heard = new Set<() => void>();

export async function refreshPlugins(client: Client) {
  const now = await client.plugins();
  if (JSON.stringify(now) === JSON.stringify(all)) return;
  all = now;
  fromPlugins(themesOf(now));
  for (const f of heard) f();
}

export function usePlugins(): Plugin[] {
  return useSyncExternalStore(
    (f) => {
      heard.add(f);
      return () => void heard.delete(f);
    },
    () => all,
  );
}

export function themesOf(plugins: Plugin[]): Named[] {
  return plugins
    .filter((p) => p.on)
    .flatMap((p) =>
      p.looks.flatMap((l) => {
        try {
          return [read(l.file, l.text)];
        } catch {
          // The others are still themes.
          return [];
        }
      }),
    );
}

/** The tab of a view: `plugin:<id>/<view>`. */
export type PluginTab = `plugin:${string}`;
export const tabOf = (p: { id: string }, view: string): PluginTab => `plugin:${p.id}/${view}`;
export function viewOf(tab: string, plugins: Plugin[]): { plugin: Plugin; view: PluginView } | null {
  const m = /^plugin:([^/]+)\/(.+)$/.exec(tab);
  const plugin = m && plugins.find((p) => p.on && p.key && p.id === m[1]);
  const view = plugin?.manifest?.views.find((v) => v.id === m?.[2]);
  return plugin && view ? { plugin, view } : null;
}

export type Host = {
  client: Pick<Client, "files" | "readFile" | "searchFiles" | "agentsNow">;
  project: Pick<Project, "id" | "name">;
  store: Pick<Storage, "getItem" | "setItem">;
  onOpen: (path: string, line?: number) => void;
  onTask: (task: string) => void;
};

const LONGEST = 100_000;
const words = (v: unknown, what: string, most = 2000): string => {
  if (typeof v !== "string" || v.length > most) throw new Error(`${what} must be text of at most ${most} letters`);
  return v;
};

/** What a page of `plugin` asked for. Everything in `args` is the page's
 *  and may be anything. */
export async function answer(host: Host, plugin: Plugin, what: string, args: unknown[]): Promise<unknown> {
  const { client, project } = host;
  const may = (m: May) => {
    if (!plugin.manifest?.may.includes(m)) throw new Error(`This plugin does not say "${m}" in what it may do`);
  };
  const key = `director.plugin.${plugin.id}.${project.id}`;
  switch (what) {
    case "project":
      return { id: project.id, name: project.name };
    case "files.list": {
      may("files");
      const found = await client.files(project.id, words(args[0], "The folder"), "");
      return found.map((f) => ({ name: f.name, dir: f.kind === "dir", size: f.size }));
    }
    case "files.read":
      may("files");
      return new TextDecoder().decode(await client.readFile(project.id, words(args[0], "The path"), ""));
    case "files.search":
      may("files");
      return client.searchFiles(project.id, words(args[0], "What is searched for", 200), true, "");
    case "files.open": {
      const line = args[1];
      host.onOpen(words(args[0], "The path"), typeof line === "number" && line > 0 ? Math.floor(line) : undefined);
      return null;
    }
    case "agents.list": {
      may("agents");
      const here = (await client.agentsNow()).filter((a) => a.project === project.id);
      return here.map((a) => ({ name: a.name, state: a.state, task: a.detail }));
    }
    case "agents.start":
      // The user sees it in the dialog and starts it, or not.
      host.onTask(words(args[0], "The task", 8000));
      return null;
    case "store.get":
      return JSON.parse(host.store.getItem(key) ?? "null") as unknown;
    case "store.set": {
      const text = JSON.stringify(args[0] ?? null);
      if (text.length > LONGEST) throw new Error("A page keeps at most 100 KB");
      host.store.setItem(key, text);
      return null;
    }
    default:
      throw new Error(`There is nothing called ${words(what, "The name", 60)}`);
  }
}

/** Keys that were pressed in a page, as the app's own; nothing for others,
 *  and never what turns on the microphone. */
export function passedOn(m: Record<string, unknown>): KeyboardEvent | null {
  const on = (k: string) => m[k] === true;
  if (typeof m.key !== "string" || typeof m.code !== "string") return null;
  const e = {
    type: "keydown",
    key: m.key,
    code: m.code,
    ctrlKey: on("ctrlKey"),
    metaKey: on("metaKey"),
    altKey: on("altKey"),
    shiftKey: on("shiftKey"),
  };
  return chord(e) ? new KeyboardEvent("keydown", { ...e, bubbles: true, cancelable: true }) : null;
}
