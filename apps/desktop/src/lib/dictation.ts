import { useSyncExternalStore } from "react";
import type { Client } from "./api";

/** Speech to text (row O-J04): what is said is written where the cursor
 *  was, and nothing is ever sent off with Enter. The sound goes to
 *  Director's own API on this computer and no further. */

export type DictationModel = { id: string; name: string; about: string; size: number; there: boolean };
export type DictationNow = {
  ready: boolean;
  /** What the user installs first, where there is nothing to fetch. */
  install: string | null;
  models: DictationModel[];
  /** The one that is used, or the file of the user's own. */
  model: string;
  language: string;
  words: string;
  getting: { done: number; total: number } | null;
  /** Why the last fetch ended early. */
  failed: string | null;
};

export type Listening =
  | { phase: "off" }
  | { phase: "starting" }
  | { phase: "listening"; since: number }
  | { phase: "writing" }
  /** It has to be fetched first. */
  | { phase: "setup"; now: DictationNow }
  /** Said, but there is no place for it any more. */
  | { phase: "said"; text: string }
  | { phase: "failed"; why: string };

/** Longer than this at once is too much to hear. */
const LONGEST_MS = 5 * 60_000;
const SILENCE_MS = 30_000;
/** Quieter than this is no speech. */
const QUIET = 0.012;
export const RATE = 16_000;

let state: Listening = { phase: "off" };
const heard = new Set<() => void>();
const set = (s: Listening) => {
  state = s;
  for (const f of heard) f();
};
export function useListening(): Listening {
  return useSyncExternalStore(
    (f) => {
      heard.add(f);
      return () => void heard.delete(f);
    },
    () => state,
  );
}

/** The samples as a WAV file of 16 bits, with one channel. */
export function wav(samples: Float32Array, rate = RATE): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(44 + samples.length * 2);
  const v = new DataView(out.buffer);
  const text = (at: number, s: string) => [...s].forEach((c, i) => v.setUint8(at + i, c.charCodeAt(0)));
  text(0, "RIFF");
  v.setUint32(4, out.length - 8, true);
  text(8, "WAVEfmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 1, true);
  v.setUint32(24, rate, true);
  v.setUint32(28, rate * 2, true);
  v.setUint16(32, 2, true);
  v.setUint16(34, 16, true);
  text(36, "data");
  v.setUint32(40, samples.length * 2, true);
  samples.forEach((s, i) => v.setInt16(44 + i * 2, Math.round(Math.max(-1, Math.min(1, s)) * 32767), true));
  return out;
}

/** `text` with a space before it, where a word ends right there. */
export const after = (before: string, text: string) => (before && !/[\s([{"'`/@#]$/.test(before) ? ` ${text}` : text);

export function loudness(samples: Float32Array): number {
  let sum = 0;
  for (const s of samples) sum += s * s;
  return Math.sqrt(sum / (samples.length || 1));
}

const EDITOR = ".xterm, .monaco-editor";
const NO_TEXT = ["button", "checkbox", "radio", "range", "color", "file", "submit", "reset", "password"];
/** Where text can be written, from what has the cursor. */
function place(el: Element | null): HTMLElement | null {
  if (!(el instanceof HTMLElement)) return null;
  if (el.closest(EDITOR) || el.isContentEditable) return el;
  if (el instanceof HTMLTextAreaElement) return el.readOnly || el.disabled ? null : el;
  if (el instanceof HTMLInputElement) return el.readOnly || el.disabled || NO_TEXT.includes(el.type) ? null : el;
  return null;
}

/** Writes at the cursor of `el`, so that it can be undone there. */
function put(el: HTMLElement, text: string): boolean {
  if (!el.isConnected) return false;
  el.focus();
  if (el.closest(EDITOR)) {
    // Both take a paste themselves: a terminal tells its program that it is
    // one, so nothing in it runs by itself.
    const clipboardData = new DataTransfer();
    // What stands before the cursor of a program is not known, so what is
    // said next is kept apart by a space behind it.
    clipboardData.setData("text/plain", el.closest(".xterm") ? `${text} ` : text);
    el.dispatchEvent(new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true }));
    return true;
  }
  let before = "";
  if (el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement) {
    before = el.value.slice(0, el.selectionStart ?? el.value.length);
  } else {
    const s = getSelection();
    if (s?.anchorNode?.nodeType === Node.TEXT_NODE) before = (s.anchorNode.textContent ?? "").slice(0, s.anchorOffset);
  }
  return document.execCommand("insertText", false, after(before, text));
}

type Take = {
  to: HTMLElement;
  stream: MediaStream;
  recorder: MediaRecorder;
  sound: AudioContext;
  level: () => number;
  timer: ReturnType<typeof setInterval>;
};
let take: Take | null = null;
/** Goes up with each start and stop, so what was given up stays so. */
let turn = 0;
let client: Client | null = null;
export const dictateWith = (c: Client) => void (client = c);

/** How loud it is now, for what shows that it hears something. */
export const level = () => take?.level() ?? 0;

function release() {
  if (!take) return;
  clearInterval(take.timer);
  for (const t of take.stream.getTracks()) t.stop();
  void take.sound.close();
  take = null;
}

const noMicrophone = (e: Error) =>
  e.name === "NotAllowedError"
    ? "The microphone is not allowed. Allow it for Director in the settings of your computer."
    : e.name === "NotFoundError"
      ? "No microphone was found."
      : e.message;

/** Listens, for what has the cursor or for `to`. */
export async function begin(to?: HTMLElement | null) {
  if (!client || state.phase === "listening" || state.phase === "starting" || state.phase === "writing") return;
  const el = place(to ?? document.activeElement);
  if (!el) return set({ phase: "failed", why: "Click where it should be written first." });
  const mine = ++turn;
  set({ phase: "starting" });
  try {
    const now = await client.dictation();
    if (mine !== turn) return;
    if (!now.ready) return set({ phase: "setup", now });
    if (!navigator.mediaDevices?.getUserMedia || !("MediaRecorder" in window))
      return set({ phase: "failed", why: "This system does not give apps the microphone." });
    const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, noiseSuppression: true } });
    if (mine !== turn) return stream.getTracks().forEach((t) => t.stop());
    const sound = new AudioContext();
    const look = sound.createAnalyser();
    look.fftSize = 1024;
    sound.createMediaStreamSource(stream).connect(look);
    const now16 = new Float32Array(look.fftSize);
    const recorder = new MediaRecorder(stream);
    const since = Date.now();
    let spoke = since;
    const hear = () => {
      look.getFloatTimeDomainData(now16);
      return loudness(now16);
    };
    const timer = setInterval(() => {
      const t = Date.now();
      if (hear() > QUIET) spoke = t;
      if (t - since > LONGEST_MS || t - spoke > SILENCE_MS) void finish();
    }, 250);
    take = { to: el, stream, recorder, sound, level: hear, timer };
    recorder.start();
    set({ phase: "listening", since });
  } catch (e) {
    release();
    if (mine === turn) set({ phase: "failed", why: noMicrophone(e as Error) });
  }
}

/** Stops, and writes what was said. */
export async function finish() {
  const t = take;
  if (!t || !client || state.phase !== "listening") return;
  const mine = ++turn;
  set({ phase: "writing" });
  try {
    const pieces: Blob[] = [];
    const over = new Promise<void>((done) => {
      t.recorder.ondataavailable = (e) => pieces.push(e.data);
      t.recorder.onstop = () => done();
    });
    t.recorder.stop();
    await over;
    release();
    const sound = await new OfflineAudioContext(1, 1, RATE).decodeAudioData(await new Blob(pieces).arrayBuffer());
    const { text } = await client.hear(new Blob([wav(sound.getChannelData(0))]));
    if (mine !== turn) return;
    if (!text) return set({ phase: "failed", why: "No words were heard." });
    set(put(t.to, text) ? { phase: "off" } : { phase: "said", text });
  } catch (e) {
    release();
    if (mine === turn) set({ phase: "failed", why: (e as Error).message });
  }
}

/** Nothing of it is written. */
export function cancel() {
  turn++;
  if (take?.recorder.state === "recording") take.recorder.stop();
  release();
  set({ phase: "off" });
}

let down = 0;
/** The shortcut: a tap begins and ends it, and held it is for as long. */
export function pressed() {
  down = Date.now();
  if (state.phase === "listening") {
    down = 0;
    void finish();
  } else void begin();
}
export function released() {
  if (down && Date.now() - down > 500 && state.phase === "listening") void finish();
  down = 0;
}
