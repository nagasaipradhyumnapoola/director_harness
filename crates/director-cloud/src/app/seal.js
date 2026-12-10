// End-to-end encryption for the mobile web client. Same format as the Rust
// side (crates/director-cloud/src/seal.rs): HKDF-SHA256 from the project
// key, AES-256-GCM, storage key as associated data,
// "DCE1" || nonce (12) || ciphertext || tag (16).

const MAGIC = new Uint8Array([0x44, 0x43, 0x45, 0x31]);
const enc = new TextEncoder();

export function fromHex(hex) {
  if (!/^([0-9a-f]{2})*$/i.test(hex)) throw new Error("not hex");
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(2 * i, 2 * i + 2), 16);
  return out;
}

export async function sealer(projectKeyHex) {
  const raw = fromHex(projectKeyHex);
  if (raw.length !== 32) throw new Error("the project key is not 32 bytes");
  const ikm = await crypto.subtle.importKey("raw", raw, "HKDF", false, ["deriveKey"]);
  const key = await crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: enc.encode("director cloud v1"), info: enc.encode("value encryption") },
    ikm,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
  return {
    async seal(storageKey, plain) {
      const nonce = crypto.getRandomValues(new Uint8Array(12));
      const ct = new Uint8Array(
        await crypto.subtle.encrypt({ name: "AES-GCM", iv: nonce, additionalData: enc.encode(storageKey) }, key, plain),
      );
      const out = new Uint8Array(4 + 12 + ct.length);
      out.set(MAGIC, 0);
      out.set(nonce, 4);
      out.set(ct, 16);
      return out;
    },
    async open(storageKey, sealed) {
      if (sealed.length < 32 || !MAGIC.every((b, i) => sealed[i] === b)) throw new Error(`${storageKey}: not a sealed value`);
      const plain = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: sealed.slice(4, 16), additionalData: enc.encode(storageKey) },
        key,
        sealed.slice(16),
      );
      return new Uint8Array(plain);
    },
  };
}
