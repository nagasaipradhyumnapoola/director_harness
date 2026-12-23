import { describe, expect, it } from "vitest";
import text from "../../package-lock.json?raw";

describe("the packages", () => {
  // It keeps in a variable whether the page takes clicks. With two copies, a
  // dialog that was opened from a menu leaves a page that takes none.
  it("hold what menus and dialogs share only once", () => {
    const lock = JSON.parse(text) as { packages: Record<string, unknown> };
    const copies = Object.keys(lock.packages).filter((p) => p.endsWith("/@radix-ui/react-dismissable-layer"));
    expect(copies).toEqual(["node_modules/@radix-ui/react-dismissable-layer"]);
  });
});
