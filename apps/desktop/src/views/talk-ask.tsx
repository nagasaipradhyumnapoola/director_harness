import { createContext, useContext, useMemo, useState } from "react";
import { LiveDot } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { selectLook } from "@/components/who";
import { type Ask, type AskField, type Change, type ChatAct, changed, filled, startOf, webPage, within } from "@/lib/chat";
import { cn } from "@/lib/utils";

/** Where the agent works: its files are named from there. */
export const Folder = createContext("");

type Reply = Extract<ChatAct, { act: "reply" }>["reply"];

/** What an agent asks the user: whether it may do something, a few
 *  questions, or to open a page. */
export function AskCard({
  ask: a,
  name,
  onReply,
  onOpen,
}: {
  ask: Ask;
  name: string;
  onReply: (r: Reply) => Promise<boolean>;
  onOpen: (url: string) => Promise<unknown>;
}) {
  const [v, setV] = useState(() => startOf(a.fields));
  const [why, setWhy] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const folder = useContext(Folder);
  const reply = async (r: Reply) => {
    setBusy(true);
    // The card goes once it is answered.
    if (!(await onReply(r))) setBusy(false);
  };
  const page = a.url === null ? null : webPage(a.url);
  const open = async () => {
    if (!page) return;
    try {
      await onOpen(page.url);
      await reply({ fill: {} });
    } catch (e) {
      setWhy((e as Error).message);
    }
  };
  const fill = () => {
    const f = filled(a.fields, v);
    if ("why" in f) return setWhy(f.why);
    void reply(f);
  };
  return (
    <form
      aria-label={`${name} asks: ${a.title}`}
      onSubmit={(e) => {
        e.preventDefault();
        if (a.answers.length || busy) return;
        if (a.url === null) fill();
        else void open();
      }}
      className="flex min-w-0 flex-col gap-2 rounded-[12px] border border-warning/40 bg-surface-2 px-3 py-2.5"
    >
      <div className="flex items-start gap-2">
        <LiveDot tone="warning" className="mt-1.5" />
        <span className="min-w-0 flex-1 break-words font-medium text-text-1">{a.title}</span>
      </div>
      {a.text && a.text !== a.title && <div className="max-h-60 overflow-y-auto whitespace-pre-wrap break-words text-text-2">{a.text}</div>}
      {a.command && (
        <pre tabIndex={0} className="max-h-48 overflow-auto whitespace-pre-wrap break-all rounded-[8px] border border-line bg-bg px-2.5 py-1.5 font-mono text-[12px] text-text-1 outline-none focus-visible:ring-2 focus-visible:ring-info/60">
          {a.command}
        </pre>
      )}
      {!a.diffs.length &&
        a.paths.map((p) => (
          <span key={p} className="break-all font-mono text-[11px] text-text-3">
            {within(p, folder)}
          </span>
        ))}
      {a.diffs.map((d, i) => (
        <Changed key={i} change={d} />
      ))}
      {a.url !== null && (
        <div>
          <p className="break-all rounded-[8px] border border-line bg-bg px-2.5 py-1.5 font-mono text-[12px] text-text-1">{a.url}</p>
          <p className="mt-1 text-[11px] text-text-3">
            {page ? `It opens ${page.host} in your browser. Open it only if you know it.` : "This is not a page of the web, so it is not opened."}
          </p>
        </div>
      )}
      {a.fields.map((f) => (
        <FieldOf key={f.name} field={f} value={v[f.name]} onChange={(x) => { setV({ ...v, [f.name]: x }); setWhy(null); }} />
      ))}
      {why && (
        <div role="alert" className="text-[12px] text-danger">
          {why}
        </div>
      )}
      <div className="flex flex-wrap gap-1.5">
        {a.answers.map((o) => (
          <Button
            key={o.id}
            type="button"
            size="sm"
            variant={o.kind === "allow_once" ? "default" : o.kind.startsWith("reject") ? "ghost" : "secondary"}
            disabled={busy}
            onClick={() => void reply({ pick: o.id })}
          >
            {o.name}
          </Button>
        ))}
        {!a.answers.length && (
          <>
            {(a.url === null || page) && (
              <Button type="submit" size="sm" variant="default" disabled={busy}>
                {a.url === null ? (a.fields.length ? "Answer" : "Yes") : "Open the page"}
              </Button>
            )}
            <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => void reply("decline")}>
              Decline
            </Button>
          </>
        )}
      </div>
    </form>
  );
}

function FieldOf({ field: f, value, onChange }: { field: AskField; value: unknown; onChange: (v: unknown) => void }) {
  const hint = f.about && f.about !== f.title && <span className="block text-[11px] text-text-3">{f.about}</span>;
  if (f.kind === "boolean")
    return (
      <label className="flex items-start gap-2 text-text-1">
        <input type="checkbox" className="mt-0.5" checked={value === true} onChange={(e) => onChange(e.target.checked)} />
        <span>
          {f.title}
          {hint}
        </span>
      </label>
    );
  if (f.kind === "many" || (f.kind === "one" && f.choices.length <= 6)) {
    const many = f.kind === "many";
    const on = many ? (Array.isArray(value) ? (value as string[]) : []) : [value];
    return (
      <fieldset className="flex min-w-0 flex-col gap-1">
        <legend className="mb-1 text-[12px] text-text-2">
          {f.title}
          {hint}
        </legend>
        {f.choices.map((c) => (
          <label key={c.value} className="flex items-start gap-2 text-text-1">
            <input
              type={many ? "checkbox" : "radio"}
              className="mt-0.5"
              checked={on.includes(c.value)}
              onChange={(e) =>
                onChange(!many ? c.value : e.target.checked ? [...on, c.value] : on.filter((x) => x !== c.value))
              }
            />
            <span className="min-w-0 break-words">
              {c.name}
              {c.about && <span className="block text-[11px] text-text-3">{c.about}</span>}
            </span>
          </label>
        ))}
      </fieldset>
    );
  }
  return (
    <label className="block text-[12px] text-text-2">
      {f.title}
      {hint}
      {f.kind === "one" ? (
        <select value={typeof value === "string" ? value : ""} onChange={(e) => onChange(e.target.value)} className={`mt-1 ${selectLook}`}>
          <option value="">Choose…</option>
          {f.choices.map((c) => (
            <option key={c.value} value={c.value}>
              {c.name}
            </option>
          ))}
        </select>
      ) : (
        <Input
          className="mt-1"
          autoComplete="off"
          inputMode={f.kind === "text" ? undefined : "decimal"}
          value={typeof value === "string" || typeof value === "number" ? String(value) : ""}
          onChange={(e) => onChange(e.target.value)}
        />
      )}
    </label>
  );
}

/** What a change does to a file. */
export function Changed({ change }: { change: Change }) {
  const lines = useMemo(() => changed(change), [change]);
  const folder = useContext(Folder);
  return (
    <div className="min-w-0 overflow-hidden rounded-[8px] border border-line bg-bg">
      <div className="truncate border-b border-line px-2.5 py-1 font-mono text-[11px] text-text-3" title={change.path}>
        {within(change.path, folder)}
        {change.old === null && " (new)"}
      </div>
      <pre tabIndex={0} className="max-h-72 overflow-auto py-1 font-mono text-[11px] leading-[1.55] outline-none focus-visible:ring-2 focus-visible:ring-info/60">
        <div className="w-max min-w-full">
          {lines.map((l, i) => (
            <div
              key={i}
              className={cn(
                "flex gap-2 px-2.5",
                l.kind === "add" && "bg-success/10 text-text-1",
                l.kind === "del" && "bg-danger/10 text-text-1",
                l.kind === "same" && "text-text-3",
              )}
            >
              <span className="w-8 shrink-0 select-none text-right text-text-3">{l.new ?? l.old}</span>
              <span className="select-none">{l.kind === "add" ? "+" : l.kind === "del" ? "-" : " "}</span>
              <span className="whitespace-pre">{l.text}</span>
            </div>
          ))}
        </div>
      </pre>
    </div>
  );
}
