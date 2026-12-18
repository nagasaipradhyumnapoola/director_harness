import { Download, File as FileIcon, Folder, Link2, Pencil, RotateCw, Search, Trash2, Upload, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Field, Segments, Shell, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import type { Client, FileEntry, Found, Project } from "@/lib/api";
import { asText, badName, crumbs, gitLook, join, size, split } from "@/lib/files";
import { cn } from "@/lib/utils";

/** How often a folder on this computer is read again. Others are asked only
 *  when the user does, since each time is a connection. */
const EVERY_MS = 3000;
/** Searching waits until the user stops typing for this long. */
const QUIET_MS = 350;

/** The project's files, here and on the machines it is on. */
export function FilesView({ client, project }: { client: Client; project: Project }) {
  const [hosts, setHosts] = useState<string[]>([]);
  const [host, setHost] = useState("");
  const [dir, setDir] = useState("");
  const [entries, setEntries] = useState<FileEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [asking, setAsking] = useState<File[]>([]);
  const [over, setOver] = useState(false);
  const [query, setQuery] = useState("");
  const [inText, setInText] = useState(false);
  const [results, setResults] = useState<{ found: Found[]; more: boolean } | null>(null);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<FileEntry | null>(null);
  const [removing, setRemoving] = useState<FileEntry | null>(null);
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
    const asked = `${host}:${inText}:${query}`;
    searchedFor.current = asked;
    const t = setTimeout(() => {
      client
        .searchFiles(project.id, query.trim(), inText, host)
        .then((r) => searchedFor.current === asked && setResults(r))
        .catch((e: Error) => searchedFor.current === asked && setSearchError(e.message));
    }, QUIET_MS);
    return () => clearTimeout(t);
  }, [client, project.id, host, query, inText, searching]);

  const go = (to: string) => {
    setDir(to);
    setOpen(null);
  };
  const send = (files: File[], replace: boolean) =>
    run(async () => {
      try {
        for (const f of files) await client.writeFile(project.id, join(dir, f.name), host, f, replace);
      } finally {
        // What is shown of it is old now.
        if (files.some((f) => f.name === open)) setOpen(null);
        await load();
      }
    });
  const upload = (files: File[]) => {
    if (!files.length || busy) return;
    const there = new Set(entries?.map((e) => e.name));
    if (files.some((f) => there.has(f.name))) setAsking(files);
    else void send(files, false);
  };

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-12 shrink-0 items-center gap-3 border-b border-line px-4">
        {hosts.length > 0 && (
          <select
            aria-label="Where"
            value={host}
            onChange={(e) => {
              setHost(e.target.value);
              go("");
            }}
            className="h-8 rounded-[8px] border border-line bg-surface-3 px-2 text-[12px] text-text-1 outline-none focus-visible:ring-2 focus-visible:ring-info/60"
          >
            <option value="">This computer</option>
            {hosts.map((h) => (
              <option key={h}>{h}</option>
            ))}
          </select>
        )}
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
        <Button className="h-8" disabled={busy || !entries || !!error} onClick={() => picker.current?.click()}>
          <Upload /> Upload
        </Button>
        <input
          ref={picker}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            upload([...(e.target.files ?? [])]);
            e.target.value = "";
          }}
        />
      </div>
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
            // A dropped folder comes as an item that cannot be read.
            const files = [...e.dataTransfer.items]
              .filter((i) => !i.webkitGetAsEntry()?.isDirectory)
              .map((i) => i.getAsFile())
              .filter((f) => f !== null);
            upload(files);
          }}
        >
          {query.trim() ? (
            <Results
              searching={searching}
              inText={inText}
              onInText={setInText}
              results={results}
              error={searchError}
              host={host}
              onOpen={(f) => {
                const at = split(f.path);
                setQuery("");
                setDir(at.dir);
                setOpen(at.name);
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
                    onClick={() => (e.kind === "dir" ? go(join(dir, e.name)) : setOpen(e.name))}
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
                    <span className={cn("min-w-0 flex-1 truncate", gitLook(e.git)?.tone)}>{e.name}</span>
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
          <Preview
            key={`${host}:${dir}/${open}`}
            client={client}
            project={project.id}
            host={host}
            path={join(dir, open)}
            name={open}
          />
        )}
      </div>
      {renaming && (
        <RenameDialog
          entry={renaming}
          where={host}
          onClose={() => setRenaming(null)}
          onRename={async (name) => {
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
          }${host ? ` on ${host}` : ""}. It cannot be brought back here unless a version has it.`}
          action="Delete"
          danger
          error={failed}
          busy={busy}
          onClose={() => setRemoving(null)}
          onAction={() =>
            void run(async () => {
              await client.removeFile(project.id, join(dir, removing.name), removing.kind === "dir", host);
              if (open === removing.name) setOpen(null);
              setRemoving(null);
              await load();
            })
          }
        />
      )}
      {asking.length > 0 && (
        <Shell
          title={asking.length === 1 ? `Replace ${asking[0]!.name}?` : "Replace files?"}
          text={`Already in this folder${host ? ` on ${host}` : ""}: ${asking
            .filter((f) => entries?.some((e) => e.name === f.name))
            .map((f) => f.name)
            .join(", ")}. What it holds now is lost unless a version has it.`}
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

function Preview(p: { client: Client; project: string; host: string; path: string; name: string }) {
  const { client, project, path, host } = p;
  const [bytes, setBytes] = useState<Uint8Array<ArrayBuffer> | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    client
      .readFile(project, path, host)
      .then((b) => !gone && setBytes(b))
      .catch((e: Error) => !gone && setError(e.message));
    return () => {
      gone = true;
    };
  }, [client, project, path, host]);

  const shown = bytes && asText(bytes);
  const save = () => {
    if (!bytes) return;
    const url = URL.createObjectURL(new Blob([bytes]));
    const a = document.createElement("a");
    a.href = url;
    a.download = p.name;
    a.click();
    // The download reads it after this returns.
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  };
  return (
    <section aria-label={p.name} className="flex w-3/5 min-w-0 flex-col border-l border-line">
      <div className="flex h-11 shrink-0 items-center gap-2 border-b border-line px-4">
        <span className="min-w-0 flex-1 truncate font-mono text-[12px] text-text-1">{p.name}</span>
        <Button variant="ghost" className="h-8" disabled={!bytes} onClick={save}>
          <Download /> Download
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-auto p-4">
        {error ? (
          <div role="alert" className="text-danger">
            {error}
          </div>
        ) : !shown ? (
          <PixelGlyph tone="analyzing" size={14} />
        ) : "text" in shown ? (
          <pre className="font-mono text-[12px] leading-5 text-text-1">{shown.text}</pre>
        ) : (
          <div className="text-text-2">{shown.why}</div>
        )}
      </div>
    </section>
  );
}

/** What a search of the whole project found. */
function Results(p: {
  searching: boolean;
  inText: boolean;
  onInText: (v: boolean) => void;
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
