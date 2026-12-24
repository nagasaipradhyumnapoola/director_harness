import { describe, expect, it } from "vitest";
import { DIRECTOR, read } from "./theme";

describe("a theme of another terminal", () => {
  it("is read from Ghostty", () => {
    const t = read(
      "Night Owl",
      "# comment\nbackground = 011627\nforeground = #d6deeb\ncursor-color = #7e57c2\n" +
        "palette = 1=#ef5350\r\npalette = 12=#82aaff\npalette = 300=#000000\nfont-size = 14\n",
    );
    expect(t.name).toBe("Night Owl");
    expect(t.colors).toMatchObject({
      background: "#011627",
      foreground: "#d6deeb",
      cursor: "#7e57c2",
      cursorAccent: "#011627",
      red: "#ef5350",
      brightBlue: "#82aaff",
      // Not in the file.
      green: DIRECTOR.colors.green,
    });
  });

  it("is read from Warp", () => {
    const t = read(
      "x/dracula.yaml",
      "name: Dracula\naccent: '#ff79c6' # pink\nbackground: \"#282a36\"\nforeground: '#f8f8f2'\ndetails: darker\n" +
        "terminal_colors:\n  bright:\n    red: '#ff6e6e'\n  normal:\n    red: '#ff5555'\n    black: '#000'\n",
    );
    expect(t.name).toBe("Dracula");
    expect(t.colors).toMatchObject({
      background: "#282a36",
      cursor: "#ff79c6",
      red: "#ff5555",
      brightRed: "#ff6e6e",
      black: "#000000",
    });
  });

  it("lets what is selected be read", () => {
    const text = "background=#000\nforeground=#fff\nselection-background=#333333\n";
    expect(read("a", text).colors.selectionBackground).toBe("#33333359");
    expect(read("a", `${text}selection-foreground=#fff\n`).colors.selectionBackground).toBe("#333333");
  });

  it("is refused when it is something else", () => {
    expect(() => read("notes.txt", "hello = world")).toThrow(/not a theme/);
    expect(() => read("a.yaml", "background: url(x)\nforeground: red")).toThrow(/not a theme/);
  });
});
