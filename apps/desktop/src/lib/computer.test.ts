import { describe, expect, it } from "vitest";
import { type Ask, type Grant, type PhoneDo, PhoneHand, askRisk, askTitle, gesture, grantText, phoneKey, spotOn } from "./computer";

const ask: Ask = {
  id: "1",
  project: "p",
  place: null,
  what: "app",
  of: "/opt/till",
  name: "Till",
  front: false,
  risk: null,
  at: "2026-12-24T10:00:00Z",
};
const key = (key: string, more = {}) => phoneKey({ key, ctrlKey: false, metaKey: false, altKey: false, ...more });

describe("what an agent asks for", () => {
  it("says how much it is", () => {
    expect(askTitle(ask)).toBe("An agent wants to use Till");
    expect(askTitle({ ...ask, front: true })).toContain("your pointer and keyboard");
    expect(askTitle({ ...ask, what: "launch" })).toBe("An agent wants to start Till");
    expect(askRisk(ask)).toBeNull();
    expect(askRisk({ ...ask, risk: "terminal" })).toContain("any command");
  });
  it("says how long it holds", () => {
    const g: Grant = { project: "p", what: "app", id: "x", name: "Till", front: false, may: true, always: true };
    expect(grantText(g)).toContain("always allowed");
    expect(grantText({ ...g, always: false })).toContain("until Director closes");
    expect(grantText({ ...g, may: false, always: false })).toContain("not allowed");
  });
});

describe("a phone in its tile", () => {
  it("tells a tap from a long press and a swipe", () => {
    const at = (x: number, y: number, t: number) => ({ x, y, at: t });
    expect(gesture(at(0.5, 0.5, 0), at(0.505, 0.5, 90))).toEqual({ do: "tap", x: 0.5, y: 0.5 });
    expect(gesture(at(0.5, 0.5, 0), at(0.5, 0.5, 700))).toEqual({
      do: "swipe",
      from: [0.5, 0.5],
      to: [0.5, 0.5],
      ms: 700,
    });
    expect(gesture(at(0.5, 0.8, 0), at(0.5, 0.2, 20))).toEqual({ do: "swipe", from: [0.5, 0.8], to: [0.5, 0.2], ms: 80 });
  });
  it("knows where on the picture that was", () => {
    const r = { left: 100, top: 50, width: 200, height: 400 };
    expect(spotOn(r, { clientX: 150, clientY: 250 })).toEqual({ x: 0.25, y: 0.5 });
    expect(spotOn(r, { clientX: 0, clientY: 999 })).toEqual({ x: 0, y: 1 });
  });
  it("has the keys of a phone and leaves the app its own", () => {
    expect(key("a")).toEqual({ do: "type", text: "a" });
    expect(key("Escape")).toEqual({ do: "button", button: "back" });
    expect(key("F5")).toBeNull();
    expect(key("k", { ctrlKey: true })).toBeNull();
  });
  it("types letters together that come while it is busy, in order", async () => {
    const done: PhoneDo[] = [];
    const go: (() => void)[] = [];
    const hand = new PhoneHand(
      (d) => {
        done.push(d);
        return new Promise<void>((r) => go.push(r));
      },
      () => {},
    );
    for (const c of "abc") hand.do({ do: "type", text: c });
    hand.do({ do: "button", button: "enter" });
    hand.do({ do: "type", text: "d" });
    while (go.length) {
      go.shift()!();
      await new Promise((r) => setTimeout(r, 0));
    }
    expect(done).toEqual([
      { do: "type", text: "a" },
      { do: "type", text: "bc" },
      { do: "button", button: "enter" },
      { do: "type", text: "d" },
    ]);
  });
  it("does not go on after something failed", async () => {
    const said: (string | null)[] = [];
    let n = 0;
    const hand = new PhoneHand(
      () => (++n === 1 ? Promise.reject(new Error("it is off")) : Promise.resolve()),
      (e) => said.push(e?.message ?? null),
    );
    hand.do({ do: "button", button: "home" });
    hand.do({ do: "tap", x: 0, y: 0 });
    await new Promise((r) => setTimeout(r, 0));
    expect([n, said]).toEqual([1, ["it is off"]]);
    hand.do({ do: "tap", x: 0, y: 0 });
    await new Promise((r) => setTimeout(r, 0));
    expect(n).toBe(2);
  });
});
