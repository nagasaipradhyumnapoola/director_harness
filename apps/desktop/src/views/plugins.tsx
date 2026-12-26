import { ArrowUp, Ellipsis, FolderGit2, Library, RefreshCw, Trash2, Undo2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { Field, Segments, useRequest } from "@/components/form";
import { ManagedNote } from "@/components/managed";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import { Input } from "@/components/ui/input";
import { IconButton } from "@/components/ui/tip";
import { selectLook } from "@/components/who";
import type { Client, Project } from "@/lib/api";
import { appKey } from "@/lib/keys";
import {
  type Catalogs,
  type Host,
  type LookedAt,
  MAY,
  type Newer,
  type Plugin,
  type PluginView,
  answer,
  found,
  passedOn,
  refreshPlugins,
  usePlugins,
} from "@/lib/plugins";
import { cn } from "@/lib/utils";

/** A page of a plugin, in a frame that can do nothing by itself. */
export function PluginPage({
  client,
  project,
  plugin,
  view,
  onOpen,
  onTask,
}: {
  client: Client;
  project: Project;
  plugin: Plugin;
  view: PluginView;
  onOpen: Host["onOpen"];
  onTask: Host["onTask"];
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const host = useMemo<Host>(
    () => ({ client, project, store: localStorage, onOpen, onTask }),
    [client, project, onOpen, onTask],
  );
  const now = useRef(host);
  now.current = host;
  useEffect(() => {
    const said = (e: MessageEvent) => {
      const from = frame.current?.contentWindow;
      if (!from || e.source !== from) return;
      const m = e.data as Record<string, unknown> | null;
      if (m?.director === "key") {
        const k = passedOn(m);
        const does = k && appKey(k, false);
        if (k && does && does.do !== "dictate") window.dispatchEvent(k);
        return;
      }
      if (m?.director !== "ask" || typeof m.id !== "number" || typeof m.what !== "string") return;
      const id = m.id;
      // Its origin is none, so there is no other name for it; it is the
      // frame's own window that gets this.
      const say = (r: object) => from.postMessage({ director: "answer", id, ...r }, "*");
      answer(now.current, plugin, m.what, Array.isArray(m.args) ? m.args : []).then(
        (value) => say({ value }),
        (error: Error) => say({ error: error.message }),
      );
    };
    window.addEventListener("message", said);
    return () => window.removeEventListener("message", said);
  }, [plugin]);
  return (
    <iframe
      ref={frame}
      key={`${plugin.digest}/${view.id}`}
      title={`${view.name}, from the plugin ${plugin.manifest?.name ?? plugin.id}`}
      sandbox="allow-scripts allow-forms"
      referrerPolicy="no-referrer"
      src={`${client.conn.base}/plugin/${plugin.key}/${view.page.split("/").map(encodeURIComponent).join("/")}`}
      className="h-full w-full border-0 bg-bg"
    />
  );
}

/** The plugins there are, and a place to add one. */
export function PluginsSetting({ client }: { client: Client }) {
  const all = usePlugins();
  const [from, setFrom] = useState("");
  const [seen, setSeen] = useState<LookedAt | null>(null);
  const [said, setSaid] = useState<string | null>(null);
  const [lists, setLists] = useState<Catalogs | null>(null);
  const [sources, setSources] = useState(false);
  const { busy, error, run } = useRequest();
  useEffect(() => void refreshPlugins(client).catch(() => {}), [client]);
  useEffect(() => void client.catalogs().then(setLists, () => {}), [client]);
  const look = (where: string | { id: string; catalog: string }) =>
    void run(async () => {
      setSaid(null);
      const l = await client.pluginLook(where);
      if (l.same) setSaid(`${l.name} ${l.version} is installed already, and there is nothing newer.`);
      else setSeen(l);
    });
  const act = (f: () => Promise<unknown>) =>
    void run(async () => {
      setSaid(null);
      await f();
      await refreshPlugins(client);
      setLists(await client.catalogs());
    });
  return (
    <div className="flex flex-col gap-4">
      <div className="-mx-5 empty:hidden">
        <ManagedNote client={client} part="plugins" />
      </div>
      {all.map((p) => {
        const name = p.manifest?.name ?? p.id;
        const next = lists?.updates.find((u) => u.id === p.id);
        return (
          <div key={p.id} className="flex items-start gap-3 border-t border-line pt-3">
            <div className="min-w-0 flex-1">
              <div className="text-[13px] text-text-1">
                {name} <span className="font-mono text-[12px] text-text-3">{p.manifest?.version}</span>
              </div>
              {p.manifest?.description && <div className="text-[12px] text-text-2">{p.manifest.description}</div>}
              <div className="truncate text-[12px] text-text-3" title={p.from}>
                {lists?.catalogs.find((c) => c.url === p.catalog)?.name ?? p.from}
              </div>
              {p.broken && <div className="text-[12px] text-danger">It cannot be used: {p.broken}</div>}
            </div>
            {next && (
              <Button size="sm" disabled={busy} onClick={() => look({ id: p.id, catalog: next.catalog })}>
                <ArrowUp /> {`Update to ${next.next}`}
              </Button>
            )}
            <button
              type="button"
              role="switch"
              aria-checked={p.on}
              aria-label={name}
              disabled={busy || !!p.broken}
              onClick={() => act(() => client.pluginOn(p.id, !p.on))}
              className={cn(
                "mt-1 flex h-5 w-9 shrink-0 items-center rounded-full p-0.5 outline-none focus-visible:ring-2 focus-visible:ring-info/60 disabled:opacity-40",
                p.on ? "bg-info" : "bg-surface-3",
              )}
            >
              <span className={cn("size-4 rounded-full bg-white transition-transform", p.on && "translate-x-4")} />
            </button>
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <button
                  type="button"
                  aria-label={`More for ${name}`}
                  disabled={busy}
                  className="grid size-7 shrink-0 place-items-center rounded-full text-text-3 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
                >
                  <Ellipsis className="size-4" />
                </button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                {!p.catalog && (
                  <DropdownMenuItem onSelect={() => look(p.from)}>
                    <RefreshCw /> Look for a newer version
                  </DropdownMenuItem>
                )}
                {p.before && (
                  <DropdownMenuItem onSelect={() => act(() => client.pluginBack(p.id))}>
                    <Undo2 /> Go back to {p.before}
                  </DropdownMenuItem>
                )}
                <DropdownMenuItem onSelect={() => act(() => client.pluginRemove(p.id))}>
                  <Trash2 /> Remove it
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </div>
        );
      })}
      {lists && (
        <Find
          lists={lists}
          installed={all}
          busy={busy}
          onLook={look}
          onSources={() => setSources(true)}
          onRefresh={() => void run(async () => setLists(await client.catalogRefresh()))}
        />
      )}
      {sources && lists && (
        <Sources client={client} lists={lists} onLists={setLists} onClose={() => setSources(false)} />
      )}
      <form
        className="flex items-end gap-2 border-t border-line pt-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (from.trim()) look(from.trim());
        }}
      >
        <div className="min-w-0 flex-1">
          <Field
            label="Add a plugin from a folder or a Git address"
            value={from}
            placeholder="https://example.com/ann/notes#v1.0"
            onChange={(e) => setFrom(e.target.value)}
          />
        </div>
        <Button type="submit" disabled={busy || !from.trim()}>
          {busy ? "Looking" : "Look at it"}
        </Button>
      </form>
      {error && !seen && (
        <p role="alert" className="whitespace-pre-wrap text-[12px] text-danger">
          {error}
        </p>
      )}
      {said && (
        <p role="status" className="text-[12px] text-text-2">
          {said}
        </p>
      )}
      {seen && (
        <Agree
          seen={seen}
          busy={busy}
          error={error}
          onClose={() => setSeen(null)}
          onAdd={() =>
            act(async () => {
              await client.pluginAdd(seen.digest);
              setSeen(null);
              setFrom("");
            })
          }
        />
      )}
    </div>
  );
}

/** What the catalogs list, to be searched and installed from. */
function Find({
  lists,
  installed,
  busy,
  onLook,
  onSources,
  onRefresh,
}: {
  lists: Catalogs;
  installed: Plugin[];
  busy: boolean;
  onLook: (which: { id: string; catalog: string }) => void;
  onSources: () => void;
  onRefresh: () => void;
}) {
  const [words, setWords] = useState("");
  const [only, setOnly] = useState("");
  const all = found(lists.catalogs, words, only);
  const none = !lists.catalogs.length;
  return (
    <section aria-label="Plugins in catalogs" className="flex flex-col gap-2 border-t border-line pt-3">
      <div className="flex items-center gap-2">
        {none ? (
          <p className="min-w-0 flex-1 text-[12px] text-text-2">
            A catalog is a Git repository that lists plugins, such as your team's. Add one to find them here.
          </p>
        ) : (
          <>
            <Input
              type="search"
              aria-label="Search the catalogs"
              placeholder="Search the catalogs"
              value={words}
              onChange={(e) => setWords(e.target.value)}
              className="min-w-0 flex-1"
            />
            {lists.catalogs.length > 1 && (
              <select aria-label="Catalog" value={only} onChange={(e) => setOnly(e.target.value)} className={selectLook}>
                <option value="">All catalogs</option>
                {lists.catalogs.map((c) => (
                  <option key={c.url} value={c.url}>
                    {c.name}
                  </option>
                ))}
              </select>
            )}
            <IconButton label="Read the catalogs anew" disabled={busy} onClick={onRefresh}>
              <RefreshCw />
            </IconButton>
          </>
        )}
        <Button size="sm" onClick={onSources}>
          <Library /> Catalogs
        </Button>
      </div>
      {!none && !all.length && <p className="py-2 text-[12px] text-text-3">No plugin fits.</p>}
      <ul className="flex max-h-80 flex-col overflow-y-auto">
        {all.slice(0, 100).map(({ plugin: p, catalog: c }) => {
          const has = installed.some((i) => i.id === p.id);
          return (
            <li key={p.id} className="flex items-start gap-3 py-2">
              <div className="min-w-0 flex-1">
                <div className="text-[13px] text-text-1">
                  {p.name} <span className="font-mono text-[12px] text-text-3">{p.releases[0]?.version}</span>
                </div>
                {p.description && <div className="text-[12px] text-text-2">{p.description}</div>}
                <div className="truncate text-[12px] text-text-3">
                  {[p.publisher, c.name, ...p.categories].filter(Boolean).join(" · ")}
                </div>
              </div>
              {has ? (
                <span className="mt-1 text-[12px] text-text-3">Installed</span>
              ) : (
                <Button
                  size="sm"
                  disabled={busy}
                  aria-label={`Install ${p.name}`}
                  onClick={() => onLook({ id: p.id, catalog: c.url })}
                >
                  Install
                </Button>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

const NEWER: [Newer, string][] = [
  ["off", "Do nothing"],
  ["say", "Say so"],
  ["install", "Install it"],
];

/** Which catalogs there are, and what happens when they list news. */
function Sources({
  client,
  lists,
  onLists,
  onClose,
}: {
  client: Client;
  lists: Catalogs;
  onLists: (l: Catalogs) => void;
  onClose: () => void;
}) {
  const [url, setUrl] = useState("");
  const [at, setAt] = useState("main");
  const { busy, error, run } = useRequest();
  const act = (f: () => Promise<Catalogs>) => void run(async () => onLists(await f()));
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent>
        <DialogTitle>Catalogs</DialogTitle>
        <DialogDescription>
          Git repositories with a director-catalog.json at their root. Private ones are read with the Git access this
          computer has.
        </DialogDescription>
        <div className="flex min-h-0 flex-col gap-3 overflow-y-auto">
          {lists.catalogs.map((c) => (
            <div key={c.url} className="flex items-start gap-2">
              <div className="min-w-0 flex-1">
                <div className="text-[13px] text-text-1">
                  {c.name} <span className="text-[12px] text-text-3">{`${c.plugins.length} plugins`}</span>
                </div>
                <div className="truncate text-[12px] text-text-3" title={c.commit}>
                  {`${c.url}, ${c.at}`}
                </div>
                {c.failed && <div className="text-[12px] text-warning">{`The last look failed: ${c.failed}`}</div>}
                {c.skipped.length > 0 && (
                  <details className="text-[12px] text-text-3">
                    <summary>{`Entries that cannot be used: ${c.skipped.length}`}</summary>
                    {c.skipped.map((s) => (
                      <div key={s}>{s}</div>
                    ))}
                  </details>
                )}
              </div>
              <IconButton
                label={`Read ${c.name} anew`}
                disabled={busy}
                onClick={() => act(() => client.catalogRefresh(c.url))}
              >
                <RefreshCw />
              </IconButton>
              <IconButton
                label={`Forget ${c.name}. Its plugins stay`}
                disabled={busy}
                onClick={() => act(() => client.catalogRemove(c.url))}
              >
                <Trash2 />
              </IconButton>
            </div>
          ))}
          <form
            className="flex items-end gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              if (!url.trim() || busy) return;
              act(async () => {
                const l = await client.catalogAdd(url.trim(), at.trim());
                setUrl("");
                return l;
              });
            }}
          >
            <div className="min-w-0 flex-1">
              <Field
                label="Git address"
                value={url}
                placeholder="https://example.com/team/plugins.git"
                onChange={(e) => setUrl(e.target.value)}
              />
            </div>
            <div className="w-28">
              <Field label="Branch or tag" value={at} onChange={(e) => setAt(e.target.value)} />
            </div>
            <Button type="submit" disabled={busy || !url.trim()}>
              {busy ? "Reading" : "Add"}
            </Button>
          </form>
          {error && (
            <div role="alert" className="whitespace-pre-wrap text-[12px] text-danger">
              {error}
            </div>
          )}
          <div>
            <div className="mb-1.5 text-[12px] text-text-2">When a plugin has a newer version</div>
            <Segments
              label="When a plugin has a newer version"
              options={NEWER}
              value={lists.newer}
              onChange={(n) => act(() => client.catalogNewer(n))}
            />
            <p className="mt-1.5 text-[12px] text-text-3">
              {lists.newer === "install"
                ? "Director looks once a day. One that wants to do more than before waits for you."
                : lists.newer === "say"
                  ? "Director looks once a day. You install it."
                  : "Nobody looks. Read a catalog anew to see what is new."}
            </p>
          </div>
        </div>
        <div className="flex justify-end">
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            Done
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

/** What one is about to install: exactly these files, and what they may do. */
function Agree({
  seen: s,
  busy,
  error,
  onAdd,
  onClose,
}: {
  seen: LookedAt;
  busy: boolean;
  error: string | null;
  onAdd: () => void;
  onClose: () => void;
}) {
  const adds = [
    ...s.views.map((v) => ["View", v.name] as const),
    ...s.commands.map((c) => ["Command", c.name, c.run] as const),
    ...s.themes.map((t) => ["Terminal theme", t.replace(/^.*\//, "")] as const),
  ];
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent>
        <DialogTitle>
          {s.name} {s.version}
        </DialogTitle>
        <DialogDescription>
          {s.description || "It does not say what it is for."}
          {s.publisher && ` By ${s.publisher}, as it says itself.`}
        </DialogDescription>
        <div className="flex min-h-0 flex-col gap-3 overflow-y-auto">
          <div>
            <h3 className="mb-1 text-[11px] text-text-3">It adds</h3>
            <ul className="flex flex-col gap-1">
              {adds.map(([what, name, line], i) => (
                <li key={i} className="text-text-1">
                  {name} <span className="text-text-3">{what}</span>
                  {line && <code className="block break-words font-mono text-[12px] text-text-2">{line}</code>}
                </li>
              ))}
            </ul>
          </div>
          <div>
            <h3 className="mb-1 text-[11px] text-text-3">It may</h3>
            {s.may.length ? (
              <ul className="flex flex-col gap-1">
                {s.may.map((m) => (
                  <li key={m} className="text-text-1">
                    {MAY[m]}
                    {s.now && s.more.includes(m) && <span className="text-warning"> New</span>}
                  </li>
                ))}
              </ul>
            ) : (
              <div className="text-text-2">Nothing of the project, unless you give it something.</div>
            )}
          </div>
          <div className="flex items-start gap-2 text-[12px] text-text-3">
            <FolderGit2 className="mt-0.5 size-3.5 shrink-0" />
            <span className="min-w-0 break-words">
              {s.from}
              {s.commit && <span className="block font-mono">{s.commit}</span>}
              {s.now && <span className="block">Takes the place of {s.now}. You can go back.</span>}
            </span>
          </div>
        </div>
        {error && (
          <div role="alert" className="text-[12px] text-danger">
            {error}
          </div>
        )}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            Cancel
          </Button>
          <Button variant="default" disabled={busy} onClick={onAdd}>
            {s.now ? "Update" : "Install"}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
