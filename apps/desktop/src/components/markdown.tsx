import { DOMSerializer } from "prosemirror-model";
import { useEffect, useRef } from "react";
import { webPage } from "@/lib/chat";
import { read, schema } from "@/lib/markdown";
import { cn } from "@/lib/utils";
import { type Shown, type Visual, draw, drawnBefore, isOpen, visualOf } from "@/lib/visual";

/** Puts what a block of code draws in its place, with a way to its text. */
function visual(pre: HTMLElement, what: Visual, seen: Map<string, boolean>) {
  const source = pre.textContent ?? "";
  // A page is mostly shown as an example: it is looked at when asked for.
  let on = seen.get(source) ?? what !== "html";
  const box = document.createElement("div");
  box.className = "md-visual";
  const button = document.createElement("button");
  button.type = "button";
  let made: HTMLElement | null = null;
  const show = (s: Shown) => {
    if ("why" in s) {
      // It is no right diagram: its text is all there is.
      button.remove();
      pre.hidden = false;
      return;
    }
    if ("image" in s) {
      const i = document.createElement("img");
      i.alt = what === "mermaid" ? "Diagram" : "Drawing";
      i.src = s.image;
      if (s.width) i.width = s.width;
      i.onerror = () => {
        i.remove();
        button.remove();
        pre.hidden = false;
      };
      made = i;
    } else {
      const f = document.createElement("iframe");
      f.title = "Page";
      f.setAttribute("sandbox", "");
      f.srcdoc = s.page;
      made = f;
    }
    box.prepend(made);
    made.hidden = !on;
  };
  const turn = () => {
    pre.hidden = on;
    button.textContent = on ? "Show its text" : "Show it drawn";
    if (made) made.hidden = !on;
    else if (on) {
      const before = drawnBefore(what, source);
      if (before) show(before);
      else void draw(what, source).then(show, () => show({ why: "" }));
    }
  };
  button.onclick = () => {
    on = !on;
    seen.set(source, on);
    turn();
  };
  pre.replaceWith(box);
  box.append(pre, button);
  turn();
}

/** Markdown to read. It is made of nodes, never of HTML, and nothing in it
 *  is fetched. With `onPage`, a click on a link asks for that page. */
export function Markdown({
  text,
  className,
  onPage,
}: {
  text: string;
  className?: string;
  onPage?: (url: string) => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const links = !!onPage;
  /** What the user chose to see, by its text: the rest is made anew. */
  const seen = useRef(new Map<string, boolean>());
  useEffect(() => {
    const made = DOMSerializer.fromSchema(schema).serializeFragment(read(text).doc.content);
    if (links) {
      for (const a of (made as DocumentFragment).querySelectorAll<HTMLElement>("a[data-href]")) {
        const page = webPage(a.dataset.href ?? "");
        // The text of a link can say anything: where it goes is shown.
        a.title = page?.url ?? a.dataset.href ?? "";
        if (page) {
          a.tabIndex = 0;
          a.setAttribute("role", "link");
        }
      }
      // A picture would be fetched from wherever the text says.
      for (const i of (made as DocumentFragment).querySelectorAll<HTMLImageElement>("img[data-src]"))
        i.replaceWith(`[${i.alt || "picture"}: ${i.dataset.src ?? ""}]`);
      const blocks = [...(made as DocumentFragment).querySelectorAll<HTMLElement>("pre[data-info]")];
      // The last one may not be all there yet.
      if (isOpen(text)) blocks.pop();
      for (const pre of blocks) {
        const what = visualOf(pre.dataset.info ?? "", pre.textContent ?? "");
        if (what) visual(pre, what, seen.current);
      }
    }
    box.current?.replaceChildren(made);
  }, [text, links]);
  const follow = (e: React.SyntheticEvent) => {
    const a = (e.target as HTMLElement).closest<HTMLElement>("a[data-href]");
    const page = a && webPage(a.dataset.href ?? "");
    if (!page) return;
    e.preventDefault();
    onPage?.(page.url);
  };
  return (
    <div
      ref={box}
      className={cn("md-page md-read", className)}
      onClick={onPage && follow}
      onKeyDown={onPage && ((e) => e.key === "Enter" && follow(e))}
    />
  );
}
