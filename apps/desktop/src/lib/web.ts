import { target } from "./markdown";
import { preview } from "./review";

/** What a page shown in the app may use: its own styles, and pictures and
 *  fonts that are written into it. */
export const RULES =
  "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; media-src data:; form-action 'none'";

/** Pictures and styles taken in from the project, at most. */
const FILES = 60;
const BYTES = 16 * 1024 * 1024;

const isFar = (url: string) => /^(?:https?:)?\/\//i.test(url.trim());

function dataUrl(bytes: Uint8Array<ArrayBuffer>, type: string): Promise<string> {
  return new Promise((done, fail) => {
    const r = new FileReader();
    r.onload = () => done(String(r.result));
    r.onerror = () => fail(r.error);
    r.readAsDataURL(new Blob([bytes], { type }));
  });
}

/** A page of the project as one text that asks nobody for anything: styles
 *  and pictures of the project are written into it, and scripts, frames and
 *  jumps to other pages are taken out. The frame it is shown in forbids the
 *  same once more. */
export async function sealed(
  html: string,
  path: string,
  read: (file: string) => Promise<Uint8Array<ArrayBuffer>>,
): Promise<{ html: string; scripts: boolean; far: number }> {
  const doc = new DOMParser().parseFromString(html, "text/html");
  const all = (s: string) => [...doc.querySelectorAll(s)];
  let scripts = all("script").length > 0;
  let far = 0;
  let left = FILES;
  let room = BYTES;
  const take = async (url: string | null) => {
    if (!url || url.startsWith("data:")) return null;
    if (isFar(url)) {
      far++;
      return null;
    }
    const file = target(path, url);
    if (!file || left-- <= 0) return null;
    const bytes = await read(file).catch(() => null);
    if (!bytes || (room -= bytes.length) < 0) return null;
    return { file, bytes };
  };
  for (const e of all("script, base, iframe, frame, object, embed, meta[http-equiv]")) e.remove();
  for (const e of all("*"))
    for (const name of e.getAttributeNames())
      if (/^on/i.test(name)) {
        e.removeAttribute(name);
        scripts = true;
      }
  for (const e of all("link")) {
    const got = /\bstylesheet\b/i.test(e.getAttribute("rel") ?? "") ? await take(e.getAttribute("href")) : null;
    if (!got) {
      e.remove();
      continue;
    }
    const style = doc.createElement("style");
    style.textContent = new TextDecoder().decode(got.bytes);
    const media = e.getAttribute("media");
    if (media) style.media = media;
    e.replaceWith(style);
  }
  for (const e of all("img, source")) {
    e.removeAttribute("srcset");
    const src = e.getAttribute("src");
    const got = e.tagName === "IMG" ? await take(src) : null;
    const look = got && preview(got.file);
    if (got && look?.kind === "image") e.setAttribute("src", await dataUrl(got.bytes, look.type));
    else if (src && !src.startsWith("data:")) e.removeAttribute("src");
  }
  // A link would put another page in the place of this one.
  for (const e of all("a[href], area[href]")) {
    if (!e.getAttribute("title")) e.setAttribute("title", e.getAttribute("href")!);
    e.removeAttribute("href");
    e.setAttribute("style", `color:#1a5fd0;text-decoration:underline;${e.getAttribute("style") ?? ""}`);
  }
  const rules = doc.createElement("meta");
  rules.httpEquiv = "Content-Security-Policy";
  rules.content = RULES;
  doc.head.prepend(rules);
  return { html: `<!doctype html>${doc.documentElement.outerHTML}`, scripts, far };
}
