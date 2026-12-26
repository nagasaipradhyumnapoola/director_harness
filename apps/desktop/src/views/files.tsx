import { ArrowLeft, ArrowRight, Columns2, Download, File as FileIcon, FilePlus, Folder, Link2, Pencil, Regex, RotateCw, Search, Trash2, Upload, X } from "lucide-react";
import { Suspense, lazy, useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Field, Segments, Shell, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/tip";
import type { Client, FileEntry, Found, Project } from "@/lib/api";
import { badName, crumbs, gitLook, join, size, split } from "@/lib/files";
import { forget, onUnsaved, unsaved, unsavedAt } from "@/lib/doc";
import { Trail } from "@/lib/code";
import { fileLook, most } from "@/lib/looks";
import { cn } from "@/lib/utils";

// Large, and only here.
const Viewer = lazy(() => import("@/views/viewer"));
const Editor = lazy(() => import("@/views/editor"));

/** How often a folder on this computer is read again. Others are asked only
 *  when the user does, since each time is a connection. */
const EVERY_MS = 3000;
/** Searching waits until the user stops typing for this long. */
const QUIET_MS = 350;
/** A larger file is not read to be shown, only when it is downloaded. */

/** A file to upload, and its path from the folder it goes to. */
type Item = { file: File; path: string };

/** What was dropped, with paths from where it was dropped: a folder brings
 *  all it holds. The entries are taken before the first wait, while the
 *  drop can still be read. */
async function dropped(items: DataTransferItemList): Promise<Item[]> {
  const top = [...items].map((i) => i.webkitGetAsEntry()).filter((e) => e !== null);
  const out: Item[] = [];
  const walk = async (e: FileSystemEntry, at: string): Promise<void> => {
    if (e.isFile) {
      const file = await new Promise<File>((ok, no) => (e as FileSystemFileEntry).file(ok, no));
      out.push({ file, path: at + e.name });
    } else if (e.isDirectory) {
      const reader = (e as FileSystemDirectoryEntry).createReader();
      // They come in batches, until an empty one.
      for (;;) {
        const batch = await new Promise<FileSystemEntry[]>((ok, no) => reader.readEntries(ok, no));
        if (!batch.length) break;
        for (const c of batch) await walk(c, `${at}${e.name}/`);
      }
    }
  };
  for (const e of top) await walk(e, "");
  return out;
}

/** The name in this folder that an upload goes into. */
const topName = (i: Item) => i.path.split("/")[0]!;

/** The project's files, here and on the machines it is on. */
export function FilesView({
  client,
  project,
  start = "",
  startLine,
  onReview,
  onBeside,
}: {
  client: Client;
  project: Project;
  onReview: () => void;
  /** Shows a file among the agents. */
  onBeside: (path: string) => void;
  /** The file to open first. */
  start?: string;
  /** The line of it to begin at. */
  startLine?: number;
}) {
  const [hosts, setHosts] = useState<string[]>([]);
  const [host, setHost] = useState("");
  const [dir, setDir] = useState(() => split(start).dir);
  const [entries, setEntries] = useState<FileEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(() => split(start).name || null);
  const [asking, setAsking] = useState<Item[]>([]);
  const [sending, setSending] = useState<string | null>(null);
  const [over, setOver] = useState(false);
  const [query, setQuery] = useState("");
  const [inText, setInText] = useState(false);
  const [pattern, setPattern] = useState(false);
  const [results, setResults] = useState<{ found: Found[]; more: boolean } | null>(null);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<FileEntry | null>(null);
  const [removing, setRemoving] = useState<FileEntry | null>(null);
  const [line, setLine] = useState(startLine);
  const [making, setMaking] = useState(false);
  const waiting = useSyncExternalStore(onUnsaved, unsaved);
  const picker = useRef<HTMLInputElement>(null);
  const searchedFor = useRef("");
  const { busy, error: failed, run } = useRequest();
  // What is asked for now: an answer for another folder comes too late.
  const at = useRef("");
  at.current = `${host}:${dir}`;

  const load = useCallback(async () => {
    const asked = `${host}:${dir}`;
    try {
      const found = await client.files(project.id, dir, host);
      if (at.current !== asked) return;
      setEntries(found);
      setError(null);
    } catch (e) {
      if (at.current !== asked) return;
      setEntries([]);
      setError((e as Error).message);
    }
  }, [client, project.id, dir, host]);

  useEffect(() => {
    setEntries(null);
    setError(null);
    void load();
    if (host) return;
    const t = setInterval(() => !document.hidden && void load(), EVERY_MS);
    return () => clearInterval(t);
  }, [load, host]);

  useEffect(() => {
    // Without the cloud there is still this computer.
    client
      .deployments(project.id)
      .then((d) => setHosts(d.map((h) => h.host)))
      .catch(() => {});
  }, [client, project.id]);

  const searching = query.trim().length >= 2;
  useEffect(() => {
    setResults(null);
    setSearchError(null);
    if (!searching) return;
    const asked = `${host}:${inText}:${pattern}:${query}`;
    searchedFor.current = asked;
    const t = setTimeout(() => {
      client
        .searchFiles(project.id, query.trim(), inText, host, pattern)
        .then((r) => searchedFor.current === asked && setResults(r))
        .catch((e: Error) => searchedFor.current === asked && setSearchError(e.message));
    }, QUIET_MS);
    return () => clearTimeout(t);
  }, [client, project.id, host, query, inText, pattern, searching]);

  /** Where one is, to come back to. */
  type Spot = { host: string; dir: string; open: string | null; line?: number };
  const [trail] = useState(() => new Trail<Spot>());
  const here = (from?: number): Spot => ({ host, dir, open, line: from ?? line });
  const show = (to: Spot) => {
    setHost(to.host);
    setDir(to.dir);
    setOpen(to.open);
    setLine(to.line);
  };
  const visit = (to: Omit<Spot, "host">, from?: number) => {
    trail.leave(here(from));
    show({ host, ...to });
  };
  const back = () => {
    const to = trail.back(here());
    if (to) show(to);
  };
  const forward = () => {
    const to = trail.forward(here());
    if (to) show(to);
  };
  const go = (to: string) => visit({ dir: to, open: null });
  const send = (items: Item[], replace: boolean) =>
    run(async () => {
      try {
        for (const [n, i] of items.entries()) {
          if (items.length > 1) setSending(`${n + 1} of ${items.length}: ${i.path}`);
          await client.writeFile(project.id, join(dir, i.path), host, i.file, replace);
        }
      } finally {
        setSending(null);
        await load();
      }
    });
  const upload = (items: Item[]) => {
    if (!items.length || busy) return;
    const there = new Set(entries?.map((e) => e.name));
    if (items.some((i) => there.has(topName(i)))) setAsking(items);
    else void send(items, false);
  };

  return (
    <div
      className="flex h-full min-h-0 flex-col"
      onKeyDown={(e) => {
        if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
        if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
        e.preventDefault();
        if (e.key === "ArrowLeft") back();
        else forward();
      }}
    >
      <div className="flex h-12 shrink-0 items-center gap-3 border-b border-line px-4">
        {hosts.length > 0 && (
          <select
            aria-label="Where"
            value={host}
            onChange={(e) => {
              trail.leave(here());
              show({ host: e.target.value, dir: "", open: null });
            }}
            className="h-8 rounded-[8px] border border-line bg-surface-3 px-2 text-[12px] text-text-1 outline-none focus-visible:ring-2 focus-visible:ring-info/60"
          >
            <option value="">This computer</option>
            {hosts.map((h) => (
              <option key={h}>{h}</option>
            ))}
          </select>
        )}
        <div className="flex shrink-0">
          <IconButton label="Back" keys="Alt ←" disabled={!trail.can.back} onClick={back}>
            <ArrowLeft />
          </IconButton>
          <IconButton label="Forward" keys="Alt →" disabled={!trail.can.forward} onClick={forward}>
            <ArrowRight />
          </IconButton>
        </div>
        <nav aria-label="Folder" className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto text-[12px]">
          {[{ name: project.name, path: "" }, ...crumbs(dir)].map((c, i, all) => (
            <span key={c.path} className="flex shrink-0 items-center gap-1">
              {i > 0 && <span className="text-text-3">/</span>}
              <button
                onClick={() => go(c.path)}
                aria-current={i === all.length - 1 ? "page" : undefined}
                className={cn("rounded px-1 text-text-2 hover:text-text-1", i === all.length - 1 && "text-text-1")}
              >
                {c.name}
              </button>
            </span>
          ))}
        </nav>
        <div className="flex h-8 w-56 shrink-0 items-center gap-1.5 rounded-[8px] border border-line bg-surface-2 px-2 focus-within:ring-2 focus-within:ring-info/60">
          <Search className="size-3.5 shrink-0 text-text-3" />
          <input
            aria-label="Search the project"
            placeholder="Search the project"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => e.key === "Escape" && setQuery("")}
            spellCheck={false}
            className="min-w-0 flex-1 bg-transparent text-[12px] text-text-1 outline-none placeholder:text-text-3"
          />
          {query && (
            <button aria-label="Clear the search" onClick={() => setQuery("")} className="text-text-3 hover:text-text-1">
              <X className="size-3.5" />
            </button>
          )}
        </div>
        {busy && <PixelGlyph tone="shipping" size={12} />}
        <Button variant="ghost" className="h-8" aria-label="Refresh" title="Refresh" onClick={() => void load()}>
          <RotateCw />
        </Button>
        <Button
          variant="ghost"
          className="h-8"
          aria-label="New file"
          title="New file"
          disabled={busy || !entries || !!error}
          onClick={() => setMaking(true)}
        >
          <FilePlus />
        </Button>
        <Button className="h-8" disabled={busy || !entries || !!error} onClick={() => picker.current?.click()}>
          <Upload /> Upload
        </Button>
        <input
          ref={picker}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            upload([...(e.target.files ?? [])].map((file) => ({ file, path: file.name })));
            e.target.value = "";
          }}
        />
      </div>
      {sending && <div className="border-b border-line px-5 py-1.5 text-[12px] text-text-2">Uploading {sending}</div>}
      {(error ?? failed) && (
        <div role="alert" className="whitespace-pre-wrap border-b border-line px-5 py-2 text-danger">
          {error ?? failed}
        </div>
      )}
      <div className="flex min-h-0 flex-1">
        <div
          className={cn("min-w-0 flex-1 overflow-y-auto p-2", over && "bg-surface-2 outline-dashed outline-1 -outline-offset-8 outline-info")}
          onDragOver={(e) => {
            e.preventDefault();
            setOver(true);
          }}
          onDragLeave={() => setOver(false)}
          onDrop={(e) => {
            e.preventDefault();
            setOver(false);
            dropped(e.dataTransfer.items).then(upload, (err: Error) => setError(err.message));
          }}
        >
          {query.trim() ? (
            <Results
              searching={searching}
              inText={inText}
              onInText={setInText}
              pattern={pattern}
              onPattern={setPattern}
              results={results}
              error={searchError}
              host={host}
              onOpen={(f) => {
                const at = split(f.path);
                setQuery("");
                visit({ dir: at.dir, open: at.name, line: f.line });
              }}
            />
          ) : !entries ? (
            <div className="p-3">
              <PixelGlyph tone="analyzing" size={14} />
            </div>
          ) : entries.length === 0 ? (
            !error && <div className="p-3 text-text-2">This folder is empty. Drop files here to add them.</div>
          ) : (
            <ul>
              {entries.map((e) => (
                <li key={e.name} className="group flex items-center rounded-[8px] hover:bg-surface-2">
                  <button
                    disabled={e.kind === "link" || e.kind === "other"}
                    onClick={() => (e.kind === "dir" ? go(join(dir, e.through ? join(e.name, e.through) : e.name)) : visit({ dir, open: e.name }))}
                    className={cn(
                      "flex h-8 min-w-0 flex-1 items-center gap-2.5 rounded-[8px] px-3 text-left text-[13px] text-text-1 outline-none focus-visible:ring-2 focus-visible:ring-info/60 disabled:text-text-3",
                      e.name === open && "bg-surface-3",
                    )}
                  >
                    {e.kind === "dir" ? (
                      <Folder className="size-4 shrink-0 text-text-2" />
                    ) : e.kind === "link" ? (
                      <Link2 className="size-4 shrink-0" />
                    ) : (
                      <FileIcon className="size-4 shrink-0 text-text-3" />
                    )}
                    <span className={cn("min-w-0 flex-1 truncate", gitLook(e.git)?.tone)}>
                      {e.name}
                      {e.through && <span className="text-text-2">/{e.through}</span>}
                    </span>
                    {unsavedAt(waiting, project.id, host, join(dir, e.name)).length > 0 && (
                      <span className="shrink-0 text-[11px] text-info">not saved</span>
                    )}
                    {gitLook(e.git) && e.git !== "ignored" && (
                      <span className={cn("shrink-0 text-[11px]", gitLook(e.git)?.tone)}>{gitLook(e.git)?.word}</span>
                    )}
                    <span className="shrink-0 font-mono text-[11px] text-text-3">
                      {e.kind === "file" ? size(e.size) : e.kind === "link" ? "link" : ""}
                    </span>
                  </button>
                  <div className="flex shrink-0 gap-0.5 pr-1 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100">
                    <button
                      aria-label={`Rename ${e.name}`}
                      title="Rename"
                      disabled={busy}
                      onClick={() => setRenaming(e)}
                      className="rounded-full p-1.5 text-text-3 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
                    >
                      <Pencil className="size-3.5" />
                    </button>
                    <button
                      aria-label={`Delete ${e.name}`}
                      title="Delete"
                      disabled={busy}
                      onClick={() => setRemoving(e)}
                      className="rounded-full p-1.5 text-text-3 outline-none hover:bg-surface-3 hover:text-danger focus-visible:ring-2 focus-visible:ring-info/60"
                    >
                      <Trash2 className="size-3.5" />
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>
        {open !== null && (
          <Opened
            key={`${host}:${dir}/${open}`}
            client={client}
            project={project.id}
            host={host}
            path={join(dir, open)}
            name={open}
            size={entries?.find((e) => e.name === open)?.size ?? 0}
            line={line}
            onSaved={() => void load()}
            onOpen={(path, line, from) => {
              const to = split(path);
              visit({ dir: to.dir, open: to.name, line }, from);
            }}
            onReview={onReview}
            onBeside={host ? undefined : onBeside}
          />
        )}
      </div>
      {making && (
        <NewFileDialog
          where={host}
          onClose={() => setMaking(false)}
          onMake={async (name) => {
            await client.writeFile(project.id, join(dir, name), host, new Blob([]), false);
            setMaking(false);
            await load();
            setLine(undefined);
            setOpen(name);
          }}
        />
      )}
      {renaming && (
        <RenameDialog
          entry={renaming}
          where={host}
          onClose={() => setRenaming(null)}
          onRename={async (name) => {
            if (unsavedAt(waiting, project.id, host, join(dir, renaming.name)).length)
              throw new Error("It has changes that are not saved. Save or drop them first.");
            await client.renameFile(project.id, join(dir, renaming.name), join(dir, name), host);
            if (open === renaming.name) setOpen(renaming.kind === "file" ? name : null);
            setRenaming(null);
            await load();
          }}
        />
      )}
      {removing && (
        <Shell
          title={`Delete ${removing.name}?`}
          text={`${
            removing.kind === "dir"
              ? "This folder and everything in it go"
              : removing.kind === "link"
                ? "Only the link goes, not what it leads to"
                : "This file goes"
          }${host ? ` on ${host}` : ""}. It cannot be brought back here unless a version has it.${
            unsavedAt(waiting, project.id, host, join(dir, removing.name)).length
              ? " It also has changes that are not saved."
              : ""
          }`}
          action="Delete"
          danger
          error={failed}
          busy={busy}
          onClose={() => setRemoving(null)}
          onAction={() =>
            void run(async () => {
              await client.removeFile(project.id, join(dir, removing.name), removing.kind === "dir", host);
              unsavedAt(waiting, project.id, host, join(dir, removing.name)).forEach(forget);
              if (open === removing.name) setOpen(null);
              setRemoving(null);
              await load();
            })
          }
        />
      )}
      {asking.length > 0 && (
        <Shell
          title={asking.length === 1 ? `Replace ${topName(asking[0]!)}?` : "Replace files?"}
          text={`Already in this folder${host ? ` on ${host}` : ""}: ${[
            ...new Set(asking.map(topName).filter((n) => entries?.some((e) => e.name === n))),
          ].join(", ")}. What they hold now is lost unless a version has it; other files in a folder stay.`}
          action="Replace"
          danger
          onClose={() => setAsking([])}
          onAction={() => {
            const files = asking;
            setAsking([]);
            void send(files, true);
          }}
        />
      )}
    </div>
  );
}

type OpenedProps = {
  client: Client;
  project: string;
  host: string;
  path: string;
  name: string;
  size: number;
  line?: number;
  onSaved?: () => void;
  onOpen: (path: string, line?: number, from?: number) => void;
  onReview: () => void;
};

/** What is in a file: its text to edit, or why it is not shown. */
export function FileShown({ size: bytes, ...p }: OpenedProps) {
  const look = fileLook(p.name);
  if (bytes > most(look))
    return <div className="p-4 text-text-2">{size(bytes)}: too large to show here. Download it to open it.</div>;
  return (
    <Suspense
      fallback={
        <div className="p-4">
          <PixelGlyph tone="analyzing" size={14} />
        </div>
      }
    >
      {look ? (
        <Viewer
          key={p.path}
          client={p.client}
          project={p.project}
          host={p.host}
          path={p.path}
          name={p.name}
          look={look}
        />
      ) : (
        <Editor {...p} />
      )}
    </Suspense>
  );
}

/** The file that is open, and what can be done with it. */
function Opened({ onBeside, ...p }: OpenedProps & { onBeside?: (path: string) => void }) {
  const { client, project, path, host } = p;
  const [error, setError] = useState<string | null>(null);
  const [fetching, setFetching] = useState(false);
  const download = async () => {
    setFetching(true);
    setError(null);
    try {
      const url = URL.createObjectURL(new Blob([await client.readFile(project, path, host)]));
      const a = document.createElement("a");
      a.href = url;
      a.download = p.name;
      a.click();
      // The download reads it after this returns.
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setFetching(false);
    }
  };
  return (
    <section aria-label={p.name} className="flex w-3/5 min-w-0 flex-col border-l border-line">
      <div className="flex h-11 shrink-0 items-center gap-2 border-b border-line pl-4 pr-2">
        <span className="min-w-0 flex-1 truncate font-mono text-[12px] text-text-1">{p.name}</span>
        {onBeside && (
          <IconButton label="Show it beside the agents" onClick={() => onBeside(path)}>
            <Columns2 />
          </IconButton>
        )}
        <Button variant="ghost" className="h-8" disabled={fetching} onClick={() => void download()}>
          {fetching ? <PixelGlyph tone="shipping" size={12} /> : <Download />} Download
        </Button>
      </div>
      {error && (
        <div role="alert" className="border-b border-line px-4 py-2 text-danger">
          {error}
        </div>
      )}
      <div className="min-h-0 flex-1">
        <FileShown {...p} />
      </div>
    </section>
  );
}

/** What a search of the whole project found. */
function Results(p: {
  searching: boolean;
  inText: boolean;
  onInText: (v: boolean) => void;
  pattern: boolean;
  onPattern: (v: boolean) => void;
  results: { found: Found[]; more: boolean } | null;
  error: string | null;
  host: string;
  onOpen: (f: Found) => void;
}) {
  return (
    <div className="flex flex-col gap-2 p-1">
      <div className="flex items-center gap-3">
        <Segments
          label="Search in"
          value={p.inText ? "text" : "names"}
          onChange={(v) => p.onInText(v === "text")}
          options={[
            ["names", "Names"],
            ["text", "Text"],
          ]}
        />
        <IconButton
          label="Search by pattern"
          aria-pressed={p.pattern}
          className={cn(p.pattern && "bg-surface-3 text-text-1")}
          onClick={() => p.onPattern(!p.pattern)}
        >
          <Regex />
        </IconButton>
        <span className="text-[11px] text-text-3">
          {p.inText ? "Lines that hold it" : "Paths that hold it"}, ignoring case
          {p.host ? ` on ${p.host}` : ""}. What git ignores is left out.
        </span>
      </div>
      {!p.searching ? (
        <div className="px-2 text-text-2">Type at least two characters.</div>
      ) : p.error ? (
        <div role="alert" className="px-2 text-danger">
          {p.error}
        </div>
      ) : !p.results ? (
        <div className="px-2">
          <PixelGlyph tone="analyzing" size={14} />
        </div>
      ) : p.results.found.length === 0 ? (
        <div className="px-2 text-text-2">Nothing found.</div>
      ) : (
        <ul>
          {p.results.found.map((f, i) => {
            const at = split(f.path);
            return (
              <li key={`${f.path}:${f.line ?? ""}:${i}`}>
                <button
                  onClick={() => p.onOpen(f)}
                  className="flex w-full flex-col rounded-[8px] px-3 py-1.5 text-left outline-none hover:bg-surface-2 focus-visible:ring-2 focus-visible:ring-info/60"
                >
                  <span className="truncate text-[13px]">
                    {at.dir && <span className="text-text-3">{at.dir}/</span>}
                    <span className="text-text-1">{at.name}</span>
                    {f.line !== undefined && <span className="font-mono text-[11px] text-text-3"> :{f.line}</span>}
                  </span>
                  {f.text !== undefined && (
                    <span className="truncate font-mono text-[12px] text-text-2">{f.text}</span>
                  )}
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {p.results?.more && (
        <div className="px-2 text-[11px] text-text-3">Only the first 200 are shown. Search for something longer.</div>
      )}
    </div>
  );
}

function NewFileDialog(p: { where: string; onClose: () => void; onMake: (name: string) => Promise<void> }) {
  const [name, setName] = useState("");
  const { busy, error, run } = useRequest();
  const why = name ? badName(name) : null;
  return (
    <Shell
      title="New file"
      text={`An empty file in this folder${p.where ? ` on ${p.where}` : ""}.`}
      action="Create"
      error={error ?? why}
      busy={busy}
      disabled={!name || why !== null}
      onClose={p.onClose}
      onAction={() => void run(() => p.onMake(name))}
    >
      <Field label="Name" value={name} autoFocus onChange={(e) => setName(e.target.value)} />
    </Shell>
  );
}

function RenameDialog(p: {
  entry: FileEntry;
  where: string;
  onClose: () => void;
  onRename: (name: string) => Promise<void>;
}) {
  const [name, setName] = useState(p.entry.name);
  const { busy, error, run } = useRequest();
  const why = name === p.entry.name ? null : badName(name);
  return (
    <Shell
      title={`Rename ${p.entry.name}`}
      text={`A new name in the same folder${p.where ? ` on ${p.where}` : ""}. A name that is taken is refused.`}
      action="Rename"
      error={error ?? why}
      busy={busy}
      disabled={name === p.entry.name || why !== null}
      onClose={p.onClose}
      onAction={() => void run(() => p.onRename(name))}
    >
      <Field label="Name" value={name} autoFocus onChange={(e) => setName(e.target.value)} />
    </Shell>
  );
}
