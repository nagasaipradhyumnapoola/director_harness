import { useEffect, useState } from "react";
import { Field, Shell, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type { Client } from "@/lib/api";
import { inApp, tell } from "@/lib/app";
import { type SshAsk, fingerprint, onSsh, sshTitle } from "@/lib/ssh";

/** Shows what `ssh` asks while the user signs in to a machine (ADR-087). */
export function SshQuestions({ client }: { client: Client }) {
  const [asks, setAsks] = useState<SshAsk[]>([]);
  useEffect(() => {
    let gone = false;
    const look = () =>
      void client.sshAsks().then(
        (v) => !gone && setAsks(v.asks),
        () => {},
      );
    look();
    const stop = onSsh(look);
    return () => {
      gone = true;
      stop();
    };
  }, [client]);
  const a = asks[0];
  const id = a?.id;
  // The user may have begun in another window.
  useEffect(() => {
    if (id && inApp && !document.hasFocus()) void tell("show_main").catch(() => {});
  }, [id]);
  // A new question starts with an empty field.
  return a ? <SshQuestion key={a.id} client={client} a={a} /> : null;
}

function SshQuestion({ client, a }: { client: Client; a: SshAsk }) {
  const [text, setText] = useState("");
  const { busy, error, run } = useRequest();
  const say = (answer: string | null) => void run(async () => void (await client.answerSsh(a.id, answer)));
  const no = () => say(null);
  if (a.question === "password" || a.question === "once")
    return (
      <Shell
        title={sshTitle(a)}
        text="This is what ssh asks. Your answer goes to ssh and is written nowhere."
        action="Continue"
        keep="beside"
        busy={busy}
        error={error ?? (a.again ? "That was not right. Try again." : null)}
        onAction={() => say(text)}
        onClose={no}
      >
        <Field label={a.prompt} type="password" value={text} onChange={(e) => setText(e.target.value)} autoFocus />
      </Shell>
    );
  const print = a.question === "trust" ? fingerprint(a.prompt) : null;
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && no()}>
      <DialogContent onInteractOutside={(e) => e.preventDefault()}>
        <DialogTitle>{sshTitle(a)}</DialogTitle>
        <DialogDescription>
          {a.question === "trust"
            ? "This computer has not seen its host key before. Compare the fingerprint with the one the machine itself shows. If they differ, someone may be between you and it."
            : a.question === "notice"
              ? "Touch your security key when it blinks."
              : "This is what ssh asks."}
        </DialogDescription>
        {print && <p className="break-all rounded-[8px] bg-surface-1 p-3 font-mono text-[13px] text-text-1">{print}</p>}
        <pre className="max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-[11px] text-text-3">{a.prompt}</pre>
        {error && (
          <p role="alert" className="text-[12px] text-danger">
            {error}
          </p>
        )}
        <div className="flex items-center justify-end gap-2">
          {a.question === "notice" && <PixelGlyph tone="analyzing" size={12} />}
          <Button variant="ghost" onClick={no} disabled={busy} autoFocus>
            Cancel
          </Button>
          {a.question !== "notice" && (
            <Button variant="default" onClick={() => say("yes")} disabled={busy}>
              {a.question === "trust" ? "It is the same, connect" : "Yes"}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
