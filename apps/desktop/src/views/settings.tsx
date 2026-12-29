import { ArrowRight, RotateCcw, Search, X } from "lucide-react";
import { useEffect, useState, useSyncExternalStore } from "react";
import { useChosenElsewhere } from "@/lib/hooks";
import { useSettingsFile } from "@/lib/portable";
import { Segments } from "@/components/form";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/tip";
import type { Client, Settles } from "@/lib/api";
import { AWAKE, CHAT_CONTRAST, CHAT_LETTERS, CHAT_SIZE, CHAT_STEPS, CHAT_WIDTH, CLOSING, type Choice, FIRST, GUESS, LINKS_AS } from "@/lib/choice";
import { SENDS, type SendKeys, chooseSendKeys, onSendKeys, sendKeys } from "@/lib/chat";
import { ISLAND_MODE_KEY, type IslandMode, readIslandMode } from "@/lib/format";
import { type Action, SHORTCUTS, chord, keysOf, refused, setKeys, useKeys } from "@/lib/keys";
import { type Place, SECTIONS, type Setting, findSettings } from "@/lib/settings";
import { LINKS_KEY, readLinks } from "@/lib/browser";
import { cn } from "@/lib/utils";
import { selectLook } from "@/components/who";
import { onUnsaved, unsaved } from "@/lib/doc";
import { choose, chosen, NAMES } from "@/lib/language";
import { unsavedElsewhere } from "@/lib/windows";
import { ProfileFields, useWeb } from "@/views/browser";
import { AppsSetting } from "@/views/computer";
import { DictationSetting } from "@/views/dictation";
import { LookFields } from "@/views/look";
import { PluginsSetting } from "@/views/plugins";
import { UpdatesSetting } from "@/views/update";

/** What each setting is made with that is made here. */
const CONTROLS: Record<string, { control: React.ComponentType<{ client: Client }>; below?: boolean }> = {
  language: { control: LanguageSetting },
  island: { control: IslandSetting },
  awake: { control: () => <Pick of={AWAKE} label="Keep this computer awake" names={AWAKE_NAMES} /> },
  closing: { control: () => <Pick of={CLOSING} label="When the main window is closed" names={CLOSING_NAMES} /> },
  updates: { control: UpdatesSetting, below: true },
  look: { control: LookFields, below: true },
  first: { control: () => <Pick of={FIRST} label="Shortcuts in terminals" names={FIRST_NAMES} /> },
  guess: { control: () => <Pick of={GUESS} label="Show typing on other machines at once" names={GUESS_NAMES} /> },
  dictation: { control: DictationSetting, below: true },
  links: { control: LinksSetting },
  send: { control: SendSetting },
  chats: { control: ChatsSetting },
  settle: { control: SettleSetting },
  pages: { control: PagesSetting },
  profiles: { control: ProfileFields, below: true },
  apps: { control: AppsSetting, below: true },
  plugins: { control: PluginsSetting, below: true },
  keys: { control: KeysSetting, below: true },
  file: { control: FileSetting, below: true },
};

/** Every window starts again in the new language, so nothing may be
 *  unsaved. */
function LanguageSetting() {
  const waiting = [...useSyncExternalStore(onUnsaved, unsaved), ...unsavedElsewhere()].length > 0;
  return (
    <div className="flex flex-col items-end gap-1">
      <select
        aria-label="Language"
        className={selectLook}
        value={chosen()}
        disabled={waiting}
        onChange={(e) => choose(e.target.value)}
      >
        <option value="">Like this computer</option>
        {Object.entries(NAMES).map(([tag, name]) => (
          <option key={tag} value={tag} lang={tag}>
            {name}
          </option>
        ))}
      </select>
      {waiting && <p className="text-[12px] text-warning">Save your files first: the app starts again with it.</p>}
    </div>
  );
}

/** What is about the app as a whole, by task. The rest leads to where it is
 *  used. */
export function SettingsView({
  client,
  start,
  onPlace,
}: {
  client: Client;
  /** The setting to begin with. */
  start?: string;
  onPlace: (p: Place) => void;
}) {
  const [q, setQ] = useState("");
  const [section, setSection] = useState(
    () => SECTIONS.find((s) => s.settings.some((x) => x.id === start))?.id ?? SECTIONS[0]!.id,
  );
  const found = findSettings(q);
  const shown = q.trim() ? found : SECTIONS.filter((s) => s.id === section);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex h-12 shrink-0 items-center gap-3 border-b border-line px-4">
        <h1 className="text-[14px] font-semibold text-text-1">Settings</h1>
        <label className="flex h-8 w-72 items-center gap-2 rounded-full bg-surface-2 px-3 text-text-3 focus-within:ring-2 focus-within:ring-info/60">
          <Search className="size-3.5 shrink-0" />
          <input
            autoFocus
            value={q}
            onChange={(e) => setQ(e.target.value)}
            onKeyDown={(e) => e.key === "Escape" && setQ("")}
            placeholder="Find a setting"
            aria-label="Find a setting"
            className="min-w-0 flex-1 bg-transparent text-[13px] text-text-1 outline-none placeholder:text-text-3"
          />
        </label>
      </header>
      <div className="flex min-h-0 flex-1">
        <nav aria-label="Settings" className="flex w-48 shrink-0 flex-col gap-0.5 overflow-y-auto border-r border-line p-2">
          {SECTIONS.map((s) => {
            const on = q.trim() ? found.some((f) => f.id === s.id) : s.id === section;
            return (
              <button
                key={s.id}
                type="button"
                aria-current={on && !q.trim() ? "true" : undefined}
                onClick={() => {
                  setQ("");
                  setSection(s.id);
                }}
                className={cn(
                  "flex h-8 shrink-0 items-center rounded-[8px] px-2.5 text-left text-text-2 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
                  on && "bg-surface-3 text-text-1",
                  q.trim() && !on && "opacity-40",
                )}
              >
                {s.name}
              </button>
            );
          })}
        </nav>
        <div className="min-h-0 flex-1 overflow-y-auto px-6 py-4">
          <div className="max-w-[640px]">
            {shown.length === 0 && <div className="py-10 text-center text-text-3">No setting is called that.</div>}
            {shown.map((s) => (
              <section key={s.id} aria-label={s.name} className="mb-6">
                {q.trim() && <h2 className="mb-1 text-[11px] text-text-3">{s.name}</h2>}
                {s.settings.map((x) => (
                  <Row key={x.id} client={client} setting={x} onPlace={onPlace} />
                ))}
              </section>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

function Row({ client, setting: s, onPlace }: { client: Client; setting: Setting; onPlace: (p: Place) => void }) {
  const text = (
    <span className="min-w-0 flex-1">
      <span className="block text-[13px] font-medium text-text-1">{s.name}</span>
      <span className="mt-0.5 block text-[12px] text-text-3">{s.about}</span>
    </span>
  );
  if (s.at)
    return (
      <button
        type="button"
        onClick={() => onPlace(s.at!)}
        className="group -mx-3 flex w-[calc(100%+1.5rem)] items-center gap-4 rounded-[12px] px-3 py-3 text-left outline-none hover:bg-surface-2 focus-visible:ring-2 focus-visible:ring-info/60"
      >
        {text}
        <ArrowRight className="size-4 shrink-0 text-text-3 group-hover:text-text-1" />
      </button>
    );
  const c = CONTROLS[s.id];
  if (!c) return null;
  return (
    <div className={cn("py-3", !c.below && "flex flex-wrap items-center gap-x-4 gap-y-2")}>
      {text}
      <div className={cn(c.below && "mt-3")}>
        <c.control client={client} />
      </div>
    </div>
  );
}

const AWAKE_NAMES = { never: "No", work: "While agents work", screen: "The screen too" };
const CLOSING_NAMES = { end: "End Octopus", stay: "Agents go on" };
const FIRST_NAMES = { app: "Octopus first", terminal: "Terminal first" };
const AS_NAMES = { tile: "Beside it", tab: "As a tab of it" };
const GUESS_NAMES = { never: "Never", slow: "When it is slow", always: "Always" };

function Pick<T extends string>({ of, label, names }: { of: Choice<T>; label: string; names: Record<T, string> }) {
  const value = useSyncExternalStore(of.on, of.now);
  return (
    <Segments
      label={label}
      value={value}
      onChange={of.choose}
      options={of.values.map((v) => [v, names[v]])}
    />
  );
}

function IslandSetting() {
  const read = () => readIslandMode(localStorage.getItem(ISLAND_MODE_KEY));
  const [mode, setMode] = useState<IslandMode>(read);
  // The island has the same choice, in a window of its own.
  useChosenElsewhere(ISLAND_MODE_KEY, () => setMode(read()));
  return (
    <Segments
      label="Status island over other apps"
      value={mode}
      onChange={(m) => {
        localStorage.setItem(ISLAND_MODE_KEY, m);
        setMode(m);
      }}
      options={[
        ["always", "Always"],
        ["needs", "When needed"],
        ["off", "Never"],
      ]}
    />
  );
}

function SendSetting() {
  const how = useSyncExternalStore(onSendKeys, sendKeys);
  return (
    <Segments
      label="Send messages with"
      value={how}
      onChange={chooseSendKeys}
      options={(Object.keys(SENDS) as SendKeys[]).map((k) => [k, SENDS[k][0]])}
    />
  );
}

function ChatsSetting() {
  return (
    <div className="grid grid-cols-[auto_auto] items-center gap-x-3 gap-y-2 text-[12px] text-text-2 [&>*:nth-child(even)]:justify-self-end">
      <span>Text size</span>
      <Pick of={CHAT_SIZE} label="Text size" names={{ "12": "12", "13": "13", "14": "14", "16": "16", "18": "18" }} />
      <span>Width of lines</span>
      <Pick of={CHAT_WIDTH} label="Width of lines" names={{ narrow: "Narrow", usual: "Usual", full: "Full" }} />
      <span>Letters</span>
      <Pick of={CHAT_LETTERS} label="Letters" names={{ app: "Like the app", terminal: "Like the terminal" }} />
      <span>Contrast</span>
      <Pick of={CHAT_CONTRAST} label="Contrast" names={{ usual: "Usual", high: "High" }} />
      <span>Steps of agents</span>
      <Pick of={CHAT_STEPS} label="Steps of agents" names={{ all: "All", failed: "Only what went wrong", none: "None", answers: "Only the last answer" }} />
    </div>
  );
}

/** Where the file is and what is wrong with it. It is changed with any
 *  editor; what is chosen on this page is written into it by itself. */
function FileSetting() {
  const f = useSettingsFile();
  if (!f) return null;
  const not = [...f.wrong, ...f.unknown];
  return (
    <div className="flex flex-col gap-1.5 text-[12px]">
      <div className="select-text break-all rounded-[8px] bg-surface-2 px-3 py-2 font-mono text-text-2">{f.path}</div>
      {f.problem ? (
        <p role="alert" className="text-warning">
          {`${f.problem}. Your choices stay as they are on this computer until it is mended.`}
        </p>
      ) : (
        <p className="text-text-3">
          {f.exists
            ? "Changes go both ways, within seconds. A line that is missing means the usual."
            : "It is written with the first choice that is not the usual."}
        </p>
      )}
      {not.length > 0 && <p className="text-warning">{`Not used: ${not.join(", ")}`}</p>}
      <p className="text-text-3">Accounts, keys, folders and what agents may do stay on this computer.</p>
    </div>
  );
}

function LinksSetting() {
  const [links, setLinks] = useState(() => readLinks(localStorage.getItem(LINKS_KEY)));
  useChosenElsewhere(LINKS_KEY, () => setLinks(readLinks(localStorage.getItem(LINKS_KEY))));
  return (
    <div className="flex flex-col items-end gap-2">
      <select
        aria-label="Links in terminals, chats and files"
        className={selectLook}
        value={links}
        onChange={(e) => {
          localStorage.setItem(LINKS_KEY, e.target.value);
          setLinks(readLinks(e.target.value));
        }}
      >
        <option value="near">Pages of this computer in a tile</option>
        <option value="all">All in a tile</option>
        <option value="none">All in your own browser</option>
      </select>
      {links !== "none" && <Pick of={LINKS_AS} label="Where the tile of a link goes" names={AS_NAMES} />}
    </div>
  );
}

function PagesSetting({ client }: { client: Client }) {
  const web = useWeb(client);
  const [idle, setIdle] = useState<number | null>(null);
  if (!web) return null;
  const now = idle ?? web.idle;
  const after: [number, string][] = [
    [30, "After 30 minutes"],
    [120, "After 2 hours"],
    [240, "After 4 hours"],
    [720, "After 12 hours"],
    [0, "Never"],
  ];
  return (
    <select
      aria-label="Put unused pages to sleep"
      className={selectLook}
      value={now}
      onChange={(e) => {
        const next = Number(e.target.value);
        setIdle(next);
        void client.setWeb({ idle: next }).catch(() => setIdle(null));
      }}
    >
      {!after.some(([n]) => n === now) && <option value={now}>{`After ${now} minutes`}</option>}
      {after.map(([n, name]) => (
        <option key={n} value={n}>
          {name}
        </option>
      ))}
    </select>
  );
}

const DAYS: (readonly [number, string])[] = [
  [1, "After a day"],
  [3, "After 3 days"],
  [7, "After a week"],
  [30, "After 30 days"],
];

function SettleSetting({ client }: { client: Client }) {
  const [now, setNow] = useState<Settles | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    void client.settles().then(setNow, (e: Error) => setError(e.message));
  }, [client]);
  const change = (next: Settles) => {
    setNow(next);
    setError(null);
    void client.setSettles(next).then(setNow, (e: Error) => {
      setNow(now);
      setError(e.message);
    });
  };
  return (
    <div className="flex flex-col items-end gap-1.5 text-[12px]">
      {now && (
        <>
          <select
            aria-label="When quiet chats are closed"
            className={selectLook}
            value={now.after_days ?? ""}
            onChange={(e) => change({ ...now, after_days: e.target.value ? Number(e.target.value) : null })}
          >
            <option value="">Never</option>
            {DAYS.map(([n, name]) => (
              <option key={n} value={n}>
                {name}
              </option>
            ))}
            {now.after_days !== null && !DAYS.some(([n]) => n === now.after_days) && (
              <option value={now.after_days}>{`After ${now.after_days} days`}</option>
            )}
          </select>
          <label className="flex items-center gap-2 text-text-2">
            <input type="checkbox" checked={now.merged} onChange={(e) => change({ ...now, merged: e.target.checked })} />
            When its pull request is merged
          </label>
        </>
      )}
      {error && (
        <p role="alert" className="text-danger">
          {error}
        </p>
      )}
    </div>
  );
}

function KeysSetting() {
  const own = useKeys();
  const [asking, setAsking] = useState<Action | null>(null);
  const [why, setWhy] = useState<string | null>(null);
  useEffect(() => {
    if (!asking) return;
    const down = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") return setAsking(null);
      const keys = chord(e);
      if (!keys) {
        if (!["Control", "Shift", "Alt", "Meta"].includes(e.key)) setWhy("Hold Ctrl or Alt with it.");
        return;
      }
      const no = refused(asking, keys);
      if (no) return setWhy(no);
      setKeys(asking, keys);
      setAsking(null);
    };
    // Before the app takes them for the shortcut they are now.
    window.addEventListener("keydown", down, true);
    return () => window.removeEventListener("keydown", down, true);
  }, [asking]);
  return (
    <div>
      {SHORTCUTS.map((s) => {
        const keys = keysOf(s.id, own);
        const on = asking === s.id;
        return (
          <div key={s.id} className="flex min-h-10 items-center gap-1 border-t border-line">
            <span className="min-w-0 flex-1 text-text-2">{s.name}</span>
            {on && why && (
              <span role="alert" className="text-[12px] text-warning">
                {why}
              </span>
            )}
            <Button
              variant="ghost"
              size="sm"
              aria-label={`Keys for ${s.name}`}
              className={cn("min-w-24 font-mono", on && "bg-surface-3 text-text-1")}
              onClick={() => {
                setWhy(null);
                setAsking(on ? null : s.id);
              }}
            >
              {on ? "Press keys" : (keys.join(" or ") || "None")}
            </Button>
            <IconButton label="No keys" disabled={!keys.length} onClick={() => setKeys(s.id, "")}>
              <X />
            </IconButton>
            <IconButton label="As it was at first" disabled={own[s.id] === undefined} onClick={() => setKeys(s.id, null)}>
              <RotateCcw />
            </IconButton>
          </div>
        );
      })}
      <div className="flex min-h-10 items-center border-t border-line text-text-2">
        <span className="flex-1">Go to a tile</span>
        <span className="mr-16 font-mono text-[12px] text-text-3">Alt 1 to Alt 9</span>
      </div>
    </div>
  );
}
