import { expect, it } from "vitest";
import { drawing, isOpen, visualOf } from "./visual";

it("draws what is meant to be seen, and nothing else", () => {
  expect(visualOf("mermaid", "flowchart LR\n A-->B")).toBe("mermaid");
  expect(visualOf("Mermaid title=x", "pie")).toBe("mermaid");
  expect(visualOf("svg", '<svg viewBox="0 0 1 1"></svg>')).toBe("svg");
  expect(visualOf("xml", '<?xml version="1.0"?>\n<svg></svg>')).toBe("svg");
  expect(visualOf("xml", "<project/>")).toBeNull();
  expect(visualOf("svg", "not a drawing")).toBeNull();
  expect(visualOf("html", "<b>x</b>")).toBe("html");
  expect(visualOf("ts", "let a")).toBeNull();
  expect(visualOf("", "flowchart LR")).toBeNull();
  expect(visualOf("mermaid", " ")).toBeNull();
  expect(visualOf("mermaid", "x".repeat(400_000))).toBeNull();
});

it("knows a block of code that is still being written", () => {
  expect(isOpen("```mermaid\npie")).toBe(true);
  expect(isOpen("```mermaid\npie\n```")).toBe(false);
  expect(isOpen("```mermaid\npie\n```\nand ```more``` text")).toBe(false);
  expect(isOpen("````md\n```\n")).toBe(true);
  expect(isOpen("````md\n```\n````")).toBe(false);
  expect(isOpen("~~~\n```\n~~~")).toBe(false);
  expect(isOpen("- a list\n  ```svg\n<svg>")).toBe(true);
  expect(isOpen("plain `code` text")).toBe(false);
});

it("says what a drawing is when it does not", () => {
  const text = (u: string) => decodeURIComponent(u.replace("data:image/svg+xml,", ""));
  expect(text(drawing("<svg width='1'/>"))).toBe(`<svg xmlns="http://www.w3.org/2000/svg" width='1'/>`);
  const whole = '<svg xmlns="http://www.w3.org/2000/svg"/>';
  expect(text(drawing(whole))).toBe(whole);
});
