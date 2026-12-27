// Notifications on this phone. Its address at the push service is left
// sealed in the project's cloud, where only the project's own devices read
// it.

import { tr } from "./say.js";

export function b64url(bytes) {
  let s = "";
  for (const b of new Uint8Array(bytes)) s += String.fromCharCode(b);
  return btoa(s).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
}

export function fromB64url(s) {
  const b = atob(s.replaceAll("-", "+").replaceAll("_", "/"));
  return Uint8Array.from(b, (c) => c.charCodeAt(0));
}

// The pair that signs what is sent to the phones: `d` private, `p` public
// (uncompressed), both base64url.
export async function newPair() {
  const k = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
  const j = await crypto.subtle.exportKey("jwk", k.privateKey);
  const p = new Uint8Array(65);
  p[0] = 4;
  p.set(fromB64url(j.x), 1);
  p.set(fromB64url(j.y), 33);
  return { d: j.d, p: b64url(p) };
}

// The project's pair, made by the first phone that needs it.
export async function pair(api) {
  const there = await api.get("vapid");
  if (there) return there;
  await api.create("vapid", await newPair());
  // Another phone may have been first.
  return api.get("vapid");
}

export function possible() {
  return "serviceWorker" in navigator && "PushManager" in window && "Notification" in window;
}

export async function turnOn(api, device) {
  if ((await Notification.requestPermission()) !== "granted") throw new Error(tr("Notifications are blocked for this page."));
  const reg = await navigator.serviceWorker.ready;
  const { p } = await pair(api);
  // One made for another project's pair cannot be used for this one.
  await (await reg.pushManager.getSubscription())?.unsubscribe();
  const s = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: fromB64url(p) });
  await api.put(`push/${device}`, {
    endpoint: s.endpoint,
    p256dh: b64url(s.getKey("p256dh")),
    auth: b64url(s.getKey("auth")),
    origin: location.origin,
  });
}

export async function turnOff(api, device) {
  await api.remove(`push/${device}`);
  const reg = await navigator.serviceWorker.getRegistration();
  await (await reg?.pushManager.getSubscription())?.unsubscribe();
}

export async function isOn(api, device) {
  const reg = await navigator.serviceWorker.register("/sw.js");
  const s = await reg.pushManager.getSubscription();
  const there = s && (await api.get(`push/${device}`));
  return Boolean(there && there.endpoint === s.endpoint);
}
