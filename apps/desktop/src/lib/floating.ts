/** Where the floating terminal is (row O-C06), in pixels of the window. */
export type Box = { x: number; y: number; width: number; height: number };
export const FLOATING_KEY = "director.floating";
/** The shell the user took last, for the next one. */
export const SHELL_KEY = "director.shell";

const FIRST: Box = { x: 1e6, y: 1e6, width: 720, height: 380 };
const LEAST = { width: 320, height: 160 };
const EDGE = 16;

/** In the lower right corner until the user moved it. */
export function readBox(text: string | null): Box {
  try {
    const v = JSON.parse(text ?? "null") as Partial<Box> | null;
    const all = [v?.x, v?.y, v?.width, v?.height];
    return all.every((n) => Number.isFinite(n)) ? (v as Box) : FIRST;
  } catch {
    return FIRST;
  }
}

/** All of it in a window, which may have become smaller since. */
export function inside(b: Box, win: { width: number; height: number }): Box {
  const fit = (n: number, least: number, room: number) => Math.min(Math.max(n, least), Math.max(room, least));
  const width = fit(b.width, LEAST.width, win.width - 2 * EDGE);
  const height = fit(b.height, LEAST.height, win.height - 2 * EDGE);
  return {
    width,
    height,
    x: fit(b.x, EDGE, win.width - width - EDGE),
    y: fit(b.y, EDGE, win.height - height - EDGE),
  };
}
