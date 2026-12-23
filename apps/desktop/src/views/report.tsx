import { useEffect, useState } from "react";
import { Shell } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import type { Client } from "@/lib/api";

/** A report about this install that the user reads, and then sends to
 *  whoever helps them. Director sends it nowhere. */
export function ReportDialog({ client, onClose }: { client: Client; onClose: () => void }) {
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    client.supportReport().then(
      (r) => setText(r.text),
      (e: Error) => setError(e.message),
    );
  }, [client]);
  const save = () => {
    const url = URL.createObjectURL(new Blob([text ?? ""], { type: "text/plain" }));
    const a = document.createElement("a");
    a.href = url;
    a.download = "director-report.txt";
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  };
  return (
    <Shell
      title="Report a problem"
      text="Director's own errors, for whoever helps you. It is sent nowhere: read it, then copy it into your message."
      error={error}
      action={copied ? "Copied" : "Copy"}
      leave="Close"
      disabled={text === null}
      onAction={() =>
        void navigator.clipboard.writeText(text ?? "").then(
          () => setCopied(true),
          (e: Error) => setError(e.message),
        )
      }
      onClose={onClose}
    >
      {text === null && !error && <PixelGlyph tone="analyzing" size={12} />}
      {text !== null && (
        <>
          <pre
            aria-label="Report"
            className="max-h-[46vh] overflow-auto whitespace-pre-wrap break-words rounded-[12px] bg-surface-0 p-3 font-mono text-[11px] leading-relaxed text-text-2"
          >
            {text}
          </pre>
          <Button type="button" variant="ghost" className="self-start" onClick={save}>
            Save as a file
          </Button>
        </>
      )}
    </Shell>
  );
}
