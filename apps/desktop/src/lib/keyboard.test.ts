import { expect, it } from "vitest";
import { Keyboard } from "./keyboard";
import { copied, quoted } from "./terminal";

const press = (key: string, more: Partial<KeyboardEvent> = {}) =>
  ({ type: "keydown", key, code: "", ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...more }) as KeyboardEvent;

it("leaves every key alone until a program asks", () => {
  const k = new Keyboard(() => false);
  expect(k.key(press("Enter", { shiftKey: true }))).toBeNull();
  expect(k.flags).toBe(0);
});

it("tells apart keys that send the same", () => {
  const k = new Keyboard(() => false);
  k.push(5);
  expect(k.flags).toBe(1);
  expect(k.key(press("Enter"))).toBeNull();
  expect(k.key(press("Enter", { shiftKey: true }))).toBe("\x1b[13;2u");
  expect(k.key(press("Escape"))).toBe("\x1b[27u");
  expect(k.key(press("i", { ctrlKey: true }))).toBe("\x1b[105;5u");
  expect(k.key(press("I", { ctrlKey: true, shiftKey: true }))).toBe("\x1b[105;6u");
  expect(k.key(press("@", { code: "Digit2", ctrlKey: true, shiftKey: true }))).toBe("\x1b[50;6u");
  expect(k.key(press("A", { shiftKey: true }))).toBeNull();
  expect(k.key(press("ArrowUp", { ctrlKey: true }))).toBeNull();
  expect(k.key(press("€", { ctrlKey: true, altKey: true, getModifierState: () => true }))).toBeNull();
});

it("goes back to what was before, on each screen", () => {
  let full = false;
  const k = new Keyboard(() => full);
  k.push(1);
  full = true;
  expect(k.flags).toBe(0);
  k.set(1, 2);
  expect(k.flags).toBe(1);
  k.set(1, 3);
  expect(k.flags).toBe(0);
  full = false;
  k.pop(9);
  expect(k.flags).toBe(0);
  for (let n = 0; n < 100; n++) k.push(1);
  k.pop(32);
  expect(k.flags).toBe(0);
});

it("reads what a program copies, and never answers what is on the clipboard", () => {
  expect(copied(`c;${btoa("two\nlines")}`)).toBe("two\nlines");
  expect(copied(`;${btoa(String.fromCharCode(...new TextEncoder().encode("é")))}`)).toBe("é");
  expect(copied(`c;${btoa("rm x\r\n\x1b[201~\n")}`)).toBe("rm x\n[201~");
  expect(copied(`c;${btoa("echo a\n")}`)).toBe("echo a");
  expect(copied(`c;${btoa("\n")}`)).toBeNull();
  expect(copied("c;?")).toBeNull();
  expect(copied("c;%%%")).toBeNull();
  expect(copied("c;")).toBeNull();
  expect(copied("nothing")).toBeNull();
});

it("quotes what a terminal shows so that it cannot end the quote", () => {
  expect(quoted("  a  \r\nb\n\n")).toBe("```\n  a\nb\n```");
  expect(quoted("```\nx")).toBe("````\n```\nx\n````");
  expect(quoted("x".repeat(30_000)).length).toBeLessThan(20_100);
});
