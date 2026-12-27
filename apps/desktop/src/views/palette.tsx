import { Command } from "cmdk";
import { File as FileIcon, Search } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { PixelGlyph } from "@/components/glyph";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type { Client } from "@/lib/api";

export type Jump = {
  group: string;
  name: string;
  /** Told apart from others of that name, and found by it too. */
  hint?: string;
  /** Found by these as well, which are not shown. */
  words?: string;
  icon: React.ReactNode;
  keys?: string;
  run: () => void;
};

const QUIET_MS = 200;

/** Finds anything by typing: agents, views, projects, actions, files. */
export function Palette({
  client,
  project,
  jumps,
  files,
  onFile,
  onClose,
}: {
  client: Client;
  project: string | null;
  jumps: Jump[];
  /** Only the project's files. */
  files: boolean;
  onFile: (path: string) => void;
  onClose: () => void;
}) {
  const [q, setQ] = useState("");
  const [found, setFound] = useState<{ q: string; paths: string[] }>({ q: "", paths: [] });
  const asked = q.trim();
  const search = !!project && asked.length >= 2;
  useEffect(() => {
    if (!search || !project) return;
    let gone = false;
    const t = setTimeout(() => {
      client.searchFiles(project, asked, false, "").then(
        (r) => !gone && setFound({ q: asked, paths: r.found.slice(0, 30).map((f) => f.path) }),
        () => !gone && setFound({ q: asked, paths: [] }),
      );
    }, QUIET_MS);
    return () => {
      gone = true;
      clearTimeout(t);
    };
  }, [client, project, asked, search]);

  const groups = files ? [] : [...new Set(jumps.map((j) => j.group))];
  // Another query answers later, and Enter must not open what fits no more.
  const words = asked.toLowerCase().split(/\s+/);
  const paths = found.q === asked ? found.paths : found.paths.filter((p) => words.every((w) => p.toLowerCase().includes(w)));
  const went = useRef(false);
  const pick = (f: () => void) => {
    went.current = true;
    onClose();
    f();
  };
  const row =
    "flex h-9 cursor-default items-center gap-2.5 rounded-[8px] px-2.5 text-text-2 data-[selected=true]:bg-surface-3 data-[selected=true]:text-text-1 [&_svg]:size-4 [&_svg]:shrink-0";
  const head =
    "[&_[cmdk-group-heading]]:px-2.5 [&_[cmdk-group-heading]]:pb-1 [&_[cmdk-group-heading]]:pt-2 [&_[cmdk-group-heading]]:text-[11px] [&_[cmdk-group-heading]]:text-text-3";
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent
        // The keys go where the user went, not back to where they were.
        onCloseAutoFocus={(e) => went.current && e.preventDefault()}
        className="top-[14vh] w-[min(600px,92vw)] translate-y-0 gap-0 overflow-hidden p-0 [&>button:last-child]:hidden"
      >
        <DialogTitle className="sr-only">Search</DialogTitle>
        <DialogDescription className="sr-only">Type to find an agent, a view, a project or a file.</DialogDescription>
        <Command loop label="Search" className="flex min-h-0 flex-col">
          <div className="flex items-center gap-2.5 border-b border-line px-4">
            <Search className="size-4 shrink-0 text-text-3" />
            <Command.Input
              autoFocus
              value={q}
              onValueChange={setQ}
              placeholder={files ? "Open a file" : "Go to an agent, a view, a project or a file"}
              className="h-12 w-full bg-transparent text-[14px] text-text-1 outline-none placeholder:text-text-3"
            />
            {search && found.q !== asked && <PixelGlyph tone="analyzing" size={11} />}
          </div>
          <Command.List className="max-h-[52vh] overflow-y-auto p-1.5">
            <Command.Empty className="px-2.5 py-6 text-center text-text-3">
              {files && !asked ? "Type part of a name." : "Nothing found."}
            </Command.Empty>
            {groups.map((g) => (
              <Command.Group key={g} heading={g} className={head}>
                {jumps
                  .filter((j) => j.group === g)
                  .map((j, i) => (
                    <Command.Item
                      key={`${j.name}-${i}`}
                      value={`${g} ${j.name} ${j.hint ?? ""} ${i}`}
                      keywords={j.words ? [j.words] : undefined}
                      onSelect={() => pick(j.run)}
                      className={row}
                    >
                      {j.icon}
                      <span className="min-w-0 truncate">{j.name}</span>
                      {j.hint && <span className="min-w-0 truncate font-mono text-[11px] text-text-3">{j.hint}</span>}
                      {j.keys && <kbd className="ml-auto shrink-0 font-mono text-[11px] text-text-3">{j.keys}</kbd>}
                    </Command.Item>
                  ))}
              </Command.Group>
            ))}
            {search && paths.length > 0 && (
              <Command.Group heading="Files" className={head}>
                {paths.map((p) => (
                  <Command.Item
                    key={p}
                    // The server found them; they are not to be sifted again.
                    value={`file ${p} ${asked}`}
                    onSelect={() => pick(() => onFile(p))}
                    className={row}
                  >
                    <FileIcon />
                    <span className="min-w-0 truncate font-mono text-[12px]">{p}</span>
                  </Command.Item>
                ))}
              </Command.Group>
            )}
          </Command.List>
        </Command>
      </DialogContent>
    </Dialog>
  );
}
