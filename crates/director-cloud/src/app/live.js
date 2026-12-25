// A live connection to the user's computer through the relay: terminals,
// chats and the working copy as they are now. The relay passes frames it
// cannot read. Same seals as crates/director-cloud/src/live.rs: a P-384
// exchange made for this connection, mixed with the secret that only this
// phone and that computer have, then AES-256-GCM with counted nonces, so a
// frame that is lost, repeated or moved ends the connection.

import { fromHex } from "./seal.js";
import { tr } from "./say.js";

const enc = new TextEncoder();
const dec = new TextDecoder();
const HELLO = enc.encode("DLV1");
const KIND = { bytes: 1, text: 2, ask: 3, answer: 4, end: 5, taken: 6, open: 7, here: 8, more: 9 };
// How much is taken before the computer is told that there is room again.
const ACK = 64 * 1024;
const LARGEST = 1024 * 1024 - 1024;

function join(...parts) {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

const u32 = (n) => Uint8Array.of(n >>> 24, (n >>> 16) & 255, (n >>> 8) & 255, n & 255);
const read32 = (b, at) => ((b[at] << 24) | (b[at + 1] << 16) | (b[at + 2] << 8) | b[at + 3]) >>> 0;

function counter() {
  let n = 0n;
  return () => {
    const iv = new Uint8Array(12);
    new DataView(iv.buffer).setBigUint64(4, n++);
    return iv;
  };
}

async function keys(secret, shared, device, mine, theirs) {
  const ikm = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
  const key = (to, use) =>
    crypto.subtle.deriveKey(
      { name: "HKDF", hash: "SHA-384", salt: secret, info: join(enc.encode(to), mine, theirs, enc.encode(device)) },
      ikm,
      { name: "AES-GCM", length: 256 },
      false,
      [use],
    );
  return [
    await key("director live to the computer", "encrypt"),
    await key("director live to the phone", "decrypt"),
  ];
}

// What the closing code of the relay means.
export function reason(code) {
  if (code === 4401) return "revoked";
  if (code === 4404) return "away";
  if (code === 4429) return "full";
  return "lost";
}

/** One connection. `pairing` is what the pairing link held; `on` hears
 *  `here(info)` once the computer has proved itself, and `gone(why)`. */
export class Live {
  #ws;
  #on;
  #seal = null;
  #sealing = Promise.resolve();
  #opening = Promise.resolve();
  #next = 1;
  #waits = new Map();
  #streams = new Map();
  #taken = 0;
  #gone = false;

  constructor(pairing, on) {
    this.#on = on;
    const at = new URL("/v1/live", pairing.relay);
    at.protocol = at.protocol === "https:" ? "wss:" : "ws:";
    at.searchParams.set("to", pairing.live.computer);
    this.#ws = new WebSocket(at, ["director-live.v1", `director-token.${pairing.token}`]);
    this.#ws.binaryType = "arraybuffer";
    this.#ws.onclose = (e) => this.#end(reason(e.code));
    this.#ws.onopen = () => this.#start(pairing).catch(() => this.close());
  }

  async #start(p) {
    const secret = fromHex(p.live.key);
    const pair = await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-384" }, false, ["deriveBits"]);
    const mine = join(HELLO, new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey)));
    const first = new Promise((ok) => (this.#ws.onmessage = (e) => ok(new Uint8Array(e.data))));
    this.#ws.send(mine);
    const theirs = await first;
    // Nothing else comes before this phone has proved itself.
    if (theirs.length !== mine.length || !HELLO.every((b, i) => theirs[i] === b)) throw new Error("not a computer");
    const pub = await crypto.subtle.importKey("raw", theirs.slice(4), { name: "ECDH", namedCurve: "P-384" }, false, []);
    const shared = await crypto.subtle.deriveBits({ name: "ECDH", public: pub }, pair.privateKey, 384);
    const [out, into] = await keys(secret, shared, p.device, mine, theirs);
    const [sent, opened] = [counter(), counter()];
    this.#seal = (b) => crypto.subtle.encrypt({ name: "AES-GCM", iv: sent() }, out, b);
    this.#ws.onmessage = (e) => {
      const iv = opened();
      const plain = crypto.subtle.decrypt({ name: "AES-GCM", iv }, into, e.data);
      // Handled after the ones before it, whichever is opened first.
      this.#opening = Promise.all([plain, this.#opening])
        .then(([b]) => this.#got(new Uint8Array(b)))
        .catch(() => this.close());
      plain.catch(() => {});
    };
    this.#say(KIND.taken, 0);
  }

  #say(kind, n, ...rest) {
    if (this.#gone || !this.#seal) return;
    // The number of a frame is that of its place in the line.
    const sealed = this.#seal(join(Uint8Array.of(kind), u32(n), ...rest));
    this.#sealing = Promise.all([sealed, this.#sealing])
      .then(([b]) => this.#ws.readyState === 1 && this.#ws.send(b))
      .catch(() => this.close());
  }

  #got(b) {
    this.#taken += b.length;
    if (this.#taken >= ACK) {
      this.#say(KIND.taken, this.#taken);
      this.#taken = 0;
    }
    const [kind, n, rest] = [b[0], read32(b, 1), b.subarray(5)];
    if (kind === KIND.here) return this.#on.here?.(JSON.parse(dec.decode(rest)));
    if (kind === KIND.answer) {
      const w = this.#waits.get(n);
      this.#waits.delete(n);
      return w?.ok({ status: (rest[0] << 8) | rest[1], body: rest.slice(2) });
    }
    const s = this.#streams.get(n);
    if (!s) return;
    if (kind === KIND.bytes) s.on.bytes?.(rest);
    else if (kind === KIND.more) s.parts.push(rest);
    else if (kind === KIND.text) {
      const all = join(...s.parts, rest);
      s.parts = [];
      if (s.on.raw) s.on.raw(dec.decode(all));
      else s.on.text?.(JSON.parse(dec.decode(all)));
    } else if (kind === KIND.end) {
      this.#streams.delete(n);
      s.on.end?.(dec.decode(rest));
    }
  }

  #end(why) {
    if (this.#gone) return;
    this.#gone = true;
    const lost = new Error(tr("The connection to the computer ended."));
    for (const w of this.#waits.values()) w.no(lost);
    this.#waits.clear();
    for (const s of this.#streams.values()) s.on.end?.("");
    this.#streams.clear();
    this.#on.gone?.(why);
  }

  close() {
    this.#ws.close();
    this.#end("lost");
  }

  /** Asks the computer; the bytes it answers. An error says why not. */
  async bytes(method, path, body) {
    const b = body instanceof Uint8Array ? body : enc.encode(body === undefined ? "" : JSON.stringify(body));
    if (b.length > LARGEST) throw new Error(tr("This is larger than a phone sends: 1 MB."));
    if (this.#gone) throw new Error(tr("The connection to the computer ended."));
    const n = this.#next++;
    const head = enc.encode(JSON.stringify({ method, path }));
    const got = new Promise((ok, no) => this.#waits.set(n, { ok, no }));
    this.#say(KIND.ask, n, Uint8Array.of(head.length >> 8, head.length & 255), head, b);
    const r = await got;
    if (r.status >= 200 && r.status < 300) return r.body;
    let why = dec.decode(r.body);
    try {
      why = JSON.parse(why).error ?? why;
    } catch {}
    throw Object.assign(new Error(why || tr("The computer said {0}.", r.status)), { status: r.status });
  }

  async json(method, path, body) {
    return JSON.parse(dec.decode(await this.bytes(method, path, body)));
  }

  /** Opens a stream; `on` hears `bytes`, `text` (as JSON) or `raw` (as it
   *  is), and `end`. */
  open(path, on) {
    const n = this.#next++;
    this.#streams.set(n, { on, parts: [] });
    this.#say(KIND.open, n, enc.encode(path));
    return {
      bytes: (b) => this.#say(KIND.bytes, n, b),
      json: (v) => this.#say(KIND.text, n, enc.encode(JSON.stringify(v))),
      close: () => this.#streams.delete(n) && this.#say(KIND.end, n),
    };
  }
}
