/** A Mermaid diagram drawn as a picture (row O-D04). It is shown as an image,
 *  where a browser runs nothing and loads nothing. */

export type Drawn = { svg: string; width: number; height: number } | { why: string };

/** A picture has none of the app's own fonts. */
const FONT = '"Segoe UI", system-ui, -apple-system, "Noto Sans", Arial, sans-serif';

let count = 0;
export async function diagram(text: string): Promise<Drawn> {
  if (!text.trim()) return { why: "There is no diagram yet." };
  const { default: mermaid } = await import("mermaid");
  try {
    const r = await mermaid.render(`diagram-${++count}`, text, {
      config: { theme: "dark", securityLevel: "strict", fontFamily: FONT },
    });
    // It is made to fill what it is put in. A picture has a size of its own.
    const svg = r.svg.replace(/^<svg\b[^>]*>/, (tag) =>
      tag
        .replace(/\s(?:width|height)="[^"]*"/g, "")
        .replace(/max-width:[^;"]*;?/, "")
        .replace("<svg", `<svg width="${r.width}" height="${r.height}"`),
    );
    return { svg, width: r.width, height: r.height };
  } catch (e) {
    return { why: (e as Error).message };
  }
}

export const svgUrl = (svg: string) => `data:image/svg+xml,${encodeURIComponent(svg)}`;
