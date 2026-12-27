import { describe, expect, it } from "vitest";
import { agentsThere, modeNow, modes, toKeep } from "./how";

const can = { model: true, edits: true, full: true, shared: false, accounts: [], efforts: [], now: {} };

describe("how an agent starts", () => {
  it("offers only what the agent can be told", () => {
    expect(modes(can, false).map(([m]) => m)).toEqual(["ask", "edits", "full"]);
    expect(modes({ ...can, edits: false }, false).map(([m]) => m)).toEqual(["ask", "full"]);
    expect(modes({ ...can, edits: false, full: false }, false).map(([m]) => m)).toEqual(["ask"]);
  });

  it("asks nobody where nobody is", () => {
    expect(modes(can, true).map(([m]) => m)).toEqual(["edits", "full"]);
    expect(modeNow(can, { permissions: "ask" }, true)).toBe("edits");
    expect(modeNow(can, {}, false)).toBe("ask");
  });

  it("keeps a choice only when it is another one", () => {
    expect(toKeep(can, {})).toBeNull();
    expect(toKeep(can, { permissions: "ask", model: "" })).toBeNull();
    expect(toKeep({ ...can, now: { model: "opus" } }, { model: "opus" })).toBeNull();
    expect(toKeep({ ...can, now: { model: "opus", account: "work" } }, { account: "work" })).toEqual({ account: "work" });
    expect(toKeep(can, { permissions: "full" })).toEqual({ permissions: "full" });
    expect(toKeep(can, { shared_server: true })).toBeNull();
    expect(toKeep({ ...can, shared: true }, { shared_server: true })).toEqual({ shared_server: true });
    // An effort the agent does not know is not kept.
    expect(toKeep({ ...can, efforts: ["low"] }, { effort: "low" })).toEqual({ effort: "low" });
    expect(toKeep(can, { effort: "low" })).toBeNull();
  });

  it("offers in a WSL what is installed there, whatever is here", () => {
    const one = (id: string, installed: boolean) => ({
      id,
      name: id,
      installed,
      can: { ...can, accounts: ["work"] },
      chat: { ready: true, install: null },
    });
    const there = agentsThere([one("claude", true), one("codex", false)], ["codex", "new-one"]);
    expect(there.map((a) => a.id)).toEqual(["codex"]);
    expect(there[0]).toMatchObject({ installed: true, chat: null, can: { accounts: [] } });
  });
});
