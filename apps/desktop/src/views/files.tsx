import { Download, File as FileIcon, Folder, Link2, RotateCw, Upload } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Shell, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import type { Client, FileEntry, Project } from "@/lib/api";
import { asText, crumbs, join, size } from "@/lib/files";
import { cn } from "@/lib/utils";

/** How often a folder on this computer is read again. Others are asked only
 *  when the user does, since each time is a connection. */
const EVERY_MS = 3000;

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
  const picker = useRef<HTMLInputElement>(null);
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
          {!entries ? (
            <div className="p-3">
              <PixelGlyph tone="analyzing" size={14} />
            </div>
          ) : entries.length === 0 ? (
            !error && <div className="p-3 text-text-2">This folder is empty. Drop files here to add them.</div>
          ) : (
            <ul>
              {entries.map((e) => (
                <li key={e.name}>
                  <button
                    disabled={e.kind === "link" || e.kind === "other"}
                    onClick={() => (e.kind === "dir" ? go(join(dir, e.name)) : setOpen(e.name))}
                    className={cn(
                      "flex h-8 w-full items-center gap-2.5 rounded-[8px] px-3 text-left text-[13px] text-text-1 outline-none hover:bg-surface-2 focus-visible:ring-2 focus-visible:ring-info/60 disabled:text-text-3 disabled:hover:bg-transparent",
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
                    <span className="min-w-0 flex-1 truncate">{e.name}</span>
                    <span className="shrink-0 font-mono text-[11px] text-text-3">
                      {e.kind === "file" ? size(e.size) : e.kind === "link" ? "link" : ""}
                    </span>
                  </button>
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
