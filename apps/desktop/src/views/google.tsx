import { useCallback, useEffect, useState } from "react";
import { PixelGlyph } from "@/components/glyph";
import { Field, Shell, useRequest } from "@/components/form";
import { Button } from "@/components/ui/button";
import type { Client, GoogleState, GoogleUse } from "@/lib/api";
import { openPage } from "@/lib/app";

/** Whether Google is connected, looked at again while a sign-in waits. */
export function useGoogle(client: Client): { google: GoogleState | null; look: () => Promise<void> } {
  const [google, setGoogle] = useState<GoogleState | null>(null);
  const look = useCallback(
    () =>
      client.connections().then(
        (c) => setGoogle(c.google),
        () => {},
      ),
    [client],
  );
  const waits = !!google?.url;
  useEffect(() => {
    void look();
    if (!waits) return;
    const t = setInterval(() => void look(), 1500);
    return () => clearInterval(t);
  }, [look, waits]);
  return { google, look };
}

/** Says that Google is not connected, and offers to. Nothing when it is. */
export function NeedsGoogle({ google, onConnect }: { google: GoogleState | null; onConnect: () => void }) {
  if (!google || google.connected) return null;
  return (
    <div className="flex items-center gap-3 rounded-[12px] border border-line p-3">
      <span className="min-w-0 flex-1 text-[12px] text-text-2">Google is not connected yet.</span>
      <Button type="button" size="sm" onClick={onConnect}>
        Connect Google
      </Button>
    </div>
  );
}

const tick = "mt-0.5";

/** What one bot has of the owner's Google account. */
export function GoogleFields({
  google,
  use,
  onChange,
  onConnect,
  onForget,
}: {
  google: GoogleState | null;
  use: GoogleUse;
  onChange: (u: GoogleUse) => void;
  onConnect: () => void;
  onForget: () => void;
}) {
  const on = google?.connected;
  const drafts = use.drafts ?? false;
  return (
    <fieldset className="flex flex-col gap-2 rounded-[12px] border border-line p-3">
      <div className="flex items-center gap-2">
        <span className="min-w-0 flex-1 text-[12px] text-text-2">Your Gmail and Google Calendar</span>
        {!on && google && (
          <Button type="button" size="sm" onClick={onConnect}>
            Connect Google
          </Button>
        )}
        {on && google.client && (
          <Button type="button" size="sm" variant="ghost" onClick={onForget}>
            Disconnect
          </Button>
        )}
      </div>
      {(on || use.mail != null || use.days != null || drafts) && (
        <>
          <label className="flex items-start gap-2 text-text-1">
            <input
              type="checkbox"
              className={tick}
              checked={use.mail != null}
              onChange={(e) => onChange({ ...use, mail: e.target.checked ? "is:unread" : null })}
            />
            Show it my newest mails
          </label>
          {use.mail != null && (
            <Field
              label="Only those that this finds"
              value={use.mail}
              onChange={(e) => onChange({ ...use, mail: e.target.value })}
              placeholder="in:inbox"
              hint="As you would type it in Gmail's search."
            />
          )}
          <label className="flex items-start gap-2 text-text-1">
            <input
              type="checkbox"
              className={tick}
              checked={use.days != null}
              onChange={(e) => onChange({ ...use, days: e.target.checked ? 2 : null })}
            />
            Show it my calendar
          </label>
          {use.days != null && (
            <Field
              label="Days from now, 1 to 31"
              inputMode="numeric"
              value={String(use.days || "")}
              onChange={(e) => onChange({ ...use, days: Number(e.target.value.replace(/\D/g, "").slice(0, 2)) })}
            />
          )}
          <label className="flex items-start gap-2 text-text-1">
            <input
              type="checkbox"
              className={tick}
              checked={drafts}
              onChange={(e) => onChange({ ...use, drafts: e.target.checked })}
            />
            <span>
              Its mails become drafts in Gmail
              <span className="block text-[11px] text-text-3">You read them there, and send them or not.</span>
            </span>
          </label>
          {drafts && on && !google.drafts && (
            <div className="flex items-center gap-3 text-[12px] text-warning">
              <span className="min-w-0 flex-1">You did not allow drafts when you signed in.</span>
              <Button type="button" size="sm" onClick={onConnect}>
                Sign in again
              </Button>
            </div>
          )}
          <p className="text-[11px] text-text-3">
            Only for what you ask it here. Whoever else asks it, from a service, gets nothing of this. With mail or
            events before it, it only looks until you approve.
          </p>
        </>
      )}
    </fieldset>
  );
}

/** Signs in to the user's own app at Google. */
export function GoogleDialog({
  client,
  google,
  look,
  write,
  onClose,
}: {
  client: Client;
  google: GoogleState | null;
  look: () => Promise<void>;
  /** Drafts are wanted. */
  write?: boolean;
  onClose: () => void;
}) {
  const [id, setId] = useState(google?.client ?? "");
  const [secret, setSecret] = useState("");
  const [drafts, setDrafts] = useState(write || (google?.drafts ?? false));
  const [answer, setAnswer] = useState("");
  const [began, setBegan] = useState(false);
  const { busy, error, run } = useRequest();
  const waits = !!google?.url;
  const over = began && !waits && !busy;
  const worked = over && !!google?.connected && !google.why;
  useEffect(() => {
    if (worked) onClose();
    // Once it worked, whatever is new by then.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [worked]);
  return (
    <Shell
      title="Connect Google"
      text="You sign in to an app of your own at Google, so nobody else comes between. Bots see nothing of it until you switch it on for one."
      action={waits ? "Use this address" : "Open the browser"}
      leave={waits ? "Stop" : "Cancel"}
      keep={waits && "beside"}
      busy={busy}
      disabled={waits ? !answer.trim() : !id.trim()}
      error={error ?? (over && !worked ? (google?.why ?? null) : null)}
      onClose={() => {
        if (waits) void client.stopGoogle().then(look, () => {});
        onClose();
      }}
      onAction={() =>
        void run(async () => {
          if (waits) {
            await client.answerGoogle(answer.trim());
            setAnswer("");
          } else {
            const { url } = await client.signInGoogle({ client: id.trim(), secret: secret.trim(), drafts });
            await openPage(client, url);
          }
          await look();
          setBegan(true);
        })
      }
    >
      {waits ? (
        <>
          <div role="status" className="flex items-center gap-2 text-[12px] text-text-2">
            <PixelGlyph tone="shipping" size={12} /> Waits for you in the browser
          </div>
          <Field
            label="Is the browser on another device?"
            hint="It ends at a page that cannot be shown. Paste that page's address here."
            placeholder="http://127.0.0.1:…/?code=…"
            value={answer}
            onChange={(e) => setAnswer(e.target.value)}
          />
        </>
      ) : (
        <>
          <ol className="list-decimal space-y-1 pl-4 text-[12px] text-text-2">
            <li>In Google Cloud, switch on the Gmail API and the Google Calendar API.</li>
            <li>Make an OAuth client of the kind Desktop app.</li>
            <li>Publish the app to production, or Google ends each sign-in after 7 days.</li>
          </ol>
          <div>
            <Button
              type="button"
              size="sm"
              onClick={() => void openPage(client, "https://console.cloud.google.com/apis/credentials").catch(() => {})}
            >
              Open Google Cloud
            </Button>
          </div>
          <Field label="Client ID" autoFocus value={id} onChange={(e) => setId(e.target.value)} />
          <Field
            label="Client secret"
            type="password"
            value={secret}
            onChange={(e) => setSecret(e.target.value)}
            hint="Kept in this computer's keychain."
          />
          <label className="flex items-start gap-2 text-text-1">
            <input type="checkbox" className={tick} checked={drafts} onChange={(e) => setDrafts(e.target.checked)} />
            <span>
              Bots may write drafts
              <span className="block text-[11px] text-text-3">
                Google has no permission for drafts alone, so its page speaks of sending. Octopus sends nothing.
              </span>
            </span>
          </label>
        </>
      )}
    </Shell>
  );
}
