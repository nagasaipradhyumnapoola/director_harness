import { ClipboardCopy, FileText, ListTodo, MessageSquarePlus, Paperclip, Send } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Textarea } from "@/components/ui/input";
import { WhoField, remember, useKnown } from "@/components/who";
import type { Client, Handoff, Project, Thread, ThreadSummary } from "@/lib/api";
import { ago } from "@/lib/format";
import { cn } from "@/lib/utils";
import { MicButton } from "@/views/dictation";

const MODEL_KEY = "octopus.advisor.model";

/** The transcript the API returns, split into turns. */
function turns(transcript: string): { who: "you" | "advisor" | "read"; text: string }[] {
  const out: { who: "you" | "advisor" | "read"; text: string }[] = [];
  for (const block of transcript.split(/\n\n(?=you: |advisor: |  \(read: )/)) {
    for (const piece of block.split(/\n(?=  \(read: )/)) {
      if (piece.startsWith("you: ")) out.push({ who: "you", text: piece.slice(5) });
      else if (piece.startsWith("advisor: ")) out.push({ who: "advisor", text: piece.slice(9) });
      else if (piece.startsWith("  (read: ")) out.push({ who: "read", text: piece.replace(/^\s*\(read: |\)\s*$/g, "") });
      else if (out.length && piece.trim()) out[out.length - 1]!.text += `\n\n${piece}`;
    }
  }
  return out;
}

const kindIcon = { copy_prompt: ClipboardCopy, save_draft: FileText, proposal: ListTodo, send_to_agent: Send };
const kindLabel = { copy_prompt: "Prompt", save_draft: "Draft", proposal: "Proposal", send_to_agent: "Task for an agent" };

export function ChatView({
  client,
  project,
  attach,
  onAttachUsed,
  quote,
  onQuoteUsed,
}: {
  client: Client;
  project: Project;
  attach: string | null;
  onAttachUsed: () => void;
  /** What the next message starts with. */
  quote: string | null;
  onQuoteUsed: () => void;
}) {
  const known = useKnown(client);
  const [threads, setThreads] = useState<ThreadSummary[]>([]);
  const [thread, setThread] = useState<Thread | null>(null);
  const [model, setModel] = useState(() => localStorage.getItem(MODEL_KEY) ?? "");
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  useEffect(() => {
    if (!notice) return;
    const t = setTimeout(() => setNotice(null), 8000);
    return () => clearTimeout(t);
  }, [notice]);
  const [sending, setSending] = useState<Handoff | null>(null);
  const [pendingAttach, setPendingAttach] = useState<string | null>(attach);
  const end = useRef<HTMLDivElement>(null);
  const box = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    if (!quote) return;
    setDraft((d) => (d.trim() ? `${d.trimEnd()}\n\n${quote}` : quote));
    onQuoteUsed();
    requestAnimationFrame(() => {
      const el = box.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(el.value.length, el.value.length);
      el.scrollTop = el.scrollHeight;
    });
  }, [quote, onQuoteUsed]);

  useEffect(() => {
    setPendingAttach(attach);
  }, [attach]);
  const refresh = useCallback(() => client.threads(project.id).then(setThreads).catch(() => {}), [client, project.id]);
  useEffect(() => {
    setThread(null);
    void refresh();
  }, [refresh]);
  useEffect(() => {
    // Braces: newer browsers return a Promise from scrollIntoView.
    end.current?.scrollIntoView({ block: "end" });
  }, [thread]);

  const open = async (id: string) => setThread(await client.thread(project.id, id));

  const ask = async () => {
    const message = draft.trim();
    if (!message || busy) return;
    if (!thread && !model.trim()) {
      setError("Pick a model for the Advisor first.");
      return;
    }
    setBusy(true);
    setError(null);
    localStorage.setItem(MODEL_KEY, model.trim());
    try {
      const r = await client.ask(project.id, {
        message,
        model: model.trim() || undefined,
        thread: thread?.id,
        attach: thread ? undefined : (pendingAttach ?? undefined),
      });
      setDraft("");
      setThread(r.thread);
      onAttachUsed();
      setPendingAttach(null);
      if (r.stopped) setError(r.stopped);
      if (r.refused.length) setNotice(`Refused: the Advisor asked for ${r.refused.join(", ")}; it is read-only.`);
      void refresh();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  };

  const apply = async (h: Handoff) => {
    if (!thread) return;
    if (h.kind === "send_to_agent") {
      setSending(h);
      return;
    }
    try {
      const r = await client.apply(project.id, thread.id, h.n);
      if (r.text !== undefined) {
        await navigator.clipboard.writeText(r.text);
        setNotice("Prompt copied.");
      } else if (r.path) {
        setNotice(`Saved to ${r.path}`);
      }
      setThread(await client.thread(project.id, thread.id));
    } catch (e) {
      setError((e as Error).message);
    }
  };

  return (
    <div className="flex h-full min-h-0">
      <aside className="flex w-56 shrink-0 flex-col gap-1 border-r border-line p-3">
        <Button variant="ghost" className="justify-start" onClick={() => setThread(null)}>
          <MessageSquarePlus /> New conversation
        </Button>
        <div className="mt-2 px-2 text-[11px] font-medium uppercase tracking-wide text-text-3">Advisor threads</div>
        <div className="min-h-0 flex-1 overflow-y-auto">
          {threads.map((t) => (
            <button
              key={t.id}
              onClick={() => void open(t.id)}
              className={cn(
                "flex w-full flex-col items-start rounded-[8px] px-2 py-1.5 text-left hover:bg-surface-3",
                thread?.id === t.id && "bg-surface-3",
              )}
            >
              <span className="line-clamp-1 text-text-1">{t.title ?? "Untitled"}</span>
              <span className="font-mono text-[11px] text-text-3">
                {ago(t.updated_at)}
                {t.handoffs ? ` · ${t.handoffs} proposed` : ""}
                {t.attached ? " · side chat" : ""}
              </span>
            </button>
          ))}
        </div>
      </aside>

      <section className="flex min-w-0 flex-1 flex-col">
        <header className="flex items-center gap-3 border-b border-line px-5 py-3">
          <div className="min-w-0 flex-1">
            <div className="truncate text-[14px] font-semibold text-text-1">
              {thread?.title ?? "Project Advisor"}
            </div>
            <div className="text-[12px] text-text-3">
              Reads the project, never changes it. What it proposes happens only when you apply it.
            </div>
          </div>
          <WhoField
            bare
            agents={false}
            label="Advisor model"
            known={known}
            value={thread?.model ?? model}
            onChange={setModel}
            disabled={!!thread}
            className="w-56"
          />
        </header>

        <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
          {!thread && (
            <div className="mx-auto mt-16 max-w-md text-center">
              <div className="flex justify-center">
                <PixelGlyph tone="thinking" size={22} />
              </div>
              <div className="mt-4 text-[15px] font-semibold text-text-1">Talk the work through first</div>
              <p className="mt-1 text-text-2">
                Brainstorm, plan, review an agent's plan, or get a prompt written. Ask about {project.name}.
              </p>
              {pendingAttach && (
                <div className="mt-4 inline-flex items-center gap-1.5 rounded-full bg-surface-3 px-3 py-1 font-mono text-[12px] text-text-2">
                  <Paperclip className="size-3.5" /> side chat on {pendingAttach}
                </div>
              )}
            </div>
          )}
          {thread &&
            turns(thread.transcript).map((t, i) =>
              t.who === "read" ? (
                <div key={i} className="mb-1 ml-1 font-mono text-[11px] text-text-3">
                  read · {t.text}
                </div>
              ) : (
                <div key={i} className={cn("mb-4 flex", t.who === "you" && "justify-end")}>
                  <div
                    className={cn(
                      "max-w-[76%] whitespace-pre-wrap rounded-[16px] px-3.5 py-2.5 leading-relaxed",
                      t.who === "you" ? "bg-surface-3 text-text-1" : "text-text-1",
                    )}
                  >
                    {t.text}
                  </div>
                </div>
              ),
            )}
          {thread?.handoffs.map((h) => {
            const Icon = kindIcon[h.kind];
            return (
              <div key={h.n} className="mb-3 rounded-[12px] border border-line bg-surface-2 p-4">
                <div className="flex items-center gap-2">
                  <span className="grid size-7 place-items-center rounded-[8px] bg-surface-3 text-text-2">
                    <Icon className="size-4" />
                  </span>
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-text-1">{h.title}</div>
                    <div className="text-[11px] text-text-3">
                      {kindLabel[h.kind]}
                      {h.target ? ` · suggests ${h.target}` : ""}
                      {h.applied_at ? ` · applied: ${h.applied_to ?? ""}` : " · proposed, nothing has happened"}
                    </div>
                  </div>
                  <Button
                    size="sm"
                    variant={h.kind === "send_to_agent" ? "primary" : "secondary"}
                    onClick={() => void apply(h)}
                  >
                    {h.kind === "copy_prompt" ? "Copy" : h.kind === "send_to_agent" ? "Review and send" : "Save"}
                  </Button>
                </div>
                <pre className="mt-3 max-h-48 overflow-auto whitespace-pre-wrap rounded-[8px] bg-bg p-3 font-mono text-[12px] leading-relaxed text-text-2">
                  {h.content}
                </pre>
              </div>
            );
          })}
          {busy && (
            <div className="flex items-center gap-2 text-text-1">
              <PixelGlyph tone="thinking" /> Thinking
            </div>
          )}
          <div ref={end} />
        </div>

        <footer className="border-t border-line p-4">
          {error && <div className="mb-2 text-[12px] text-danger">{error}</div>}
          {notice && (
            <div role="status" className="mb-2 text-[12px] text-text-3">
              {notice}
            </div>
          )}
          <div className="flex items-end gap-2">
            <Textarea
              ref={box}
              rows={3}
              className="min-w-0 shrink"
              value={draft}
              placeholder="Ask the Advisor. Ctrl+Enter to send."
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) void ask();
              }}
            />
            <MicButton field={box} />
            <Button variant="default" size="icon" onClick={() => void ask()} disabled={busy} aria-label="Send">
              <Send />
            </Button>
          </div>
        </footer>
      </section>

      {sending && thread && (
        <SendDialog
          client={client}
          project={project}
          thread={thread}
          handoff={sending}
          onClose={async (sent) => {
            setSending(null);
            if (sent) {
              setNotice(sent);
              setThread(await client.thread(project.id, thread.id));
            }
          }}
        />
      )}
    </div>
  );
}

/** Shows the whole task before it runs; the server checks the hash of
 *  exactly this text. */
function SendDialog({
  client,
  project,
  thread,
  handoff,
  onClose,
}: {
  client: Client;
  project: Project;
  thread: Thread;
  handoff: Handoff;
  onClose: (sent: string | null) => void;
}) {
  const known = useKnown(client);
  const [target, setTarget] = useState(handoff.target ?? "");
  const [worktree, setWorktree] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const go = async () => {
    const t = target.trim();
    if (!t) {
      setError("Choose who does it.");
      return;
    }
    setBusy(true);
    try {
      await client.apply(project.id, thread.id, handoff.n, {
        confirm: true,
        content_sha256: handoff.content_sha256,
        ...(t.includes("/") ? { model: t } : { agent: t }),
        worktree,
      });
      remember(t);
      onClose(`Started on ${t}. It is among the agents.`);
    } catch (e) {
      setError((e as Error).message);
      setBusy(false);
    }
  };
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose(null)}>
      <DialogContent>
        <DialogTitle>Run this as a task?</DialogTitle>
        <DialogDescription>
          The Advisor wrote this. It runs in {project.name} only after you confirm. Read all of it.
        </DialogDescription>
        <pre className="max-h-[40vh] overflow-auto whitespace-pre-wrap rounded-[12px] border border-line bg-bg p-3 font-mono text-[12px] leading-relaxed text-text-1">
          {handoff.content}
        </pre>
        <div className="flex items-center gap-3">
          <WhoField
            bare
            label="Who does it"
            known={known}
            value={target}
            onChange={setTarget}
            className="flex-1"
          />
          <label className="flex items-center gap-2 text-text-2">
            <input type="checkbox" checked={worktree} onChange={(e) => setWorktree(e.target.checked)} />
            In its own workspace
          </label>
        </div>
        {error && (
          <div role="alert" className="max-h-32 overflow-y-auto break-words text-[12px] text-danger">
            {error}
          </div>
        )}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={() => onClose(null)} disabled={busy}>
            Cancel
          </Button>
          <Button variant="primary" onClick={() => void go()} disabled={busy}>
            Start task
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
