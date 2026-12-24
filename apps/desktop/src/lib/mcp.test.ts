import { describe, expect, it } from "vitest";
import type { McpRow } from "./api";
import { agentGets, projectGets, setAgent, setLater, setProject, stateOf, stepOf, whatOf, whoOf, whoText } from "./mcp";

const row = (r: Partial<McpRow>): McpRow => ({ name: "x", state: "ready", ...r });

describe("MCP servers", () => {
  it("offers the one step that helps", () => {
    expect(stepOf(row({}))).toBeNull();
    expect(stepOf(row({ state: "needs_value", missing: ["KEY"] }))).toBe("value");
    expect(stepOf(row({ state: "needs_sign_in" }))).toBe("sign_in");
    const no = { state: "failed", why: "it refuses the key it was given, or needs a sign-in" } as const;
    expect(stepOf(row({ ...no, url: "https://a.example" }))).toBe("sign_in");
    expect(stepOf(row({ ...no, url: "https://a.example", private: ["Authorization"] }))).toBeNull();
    expect(stepOf(row({ ...no, command: "x" }))).toBeNull();
  });

  it("says what a server is and how it does", () => {
    expect(whatOf({ command: "npx", args: ["-y", "a"] })).toBe("npx -y a");
    expect(stateOf(row({ tools: 1 })).text).toBe("Ready, 1 tool");
    expect(stateOf(row({ state: "needs_value", missing: ["A", "B"] })).text).toContain("A, B");
  });

  it("keeps who gets it when later projects are left out and back in", () => {
    let w = setProject(whoOf({}), "shop", false);
    expect([projectGets(w, "shop"), projectGets(w, "blog"), projectGets(w, "new")]).toEqual([false, true, true]);
    w = setLater(w, ["shop", "blog"], false);
    expect([projectGets(w, "shop"), projectGets(w, "blog"), projectGets(w, "new")]).toEqual([false, true, false]);
    w = setProject(w, "shop", true);
    expect(projectGets(w, "shop")).toBe(true);
    w = setLater(setProject(w, "blog", false), ["shop", "blog"], true);
    expect([projectGets(w, "shop"), projectGets(w, "blog"), projectGets(w, "new")]).toEqual([true, false, true]);
  });

  it("names those who do not get it", () => {
    const l = {
      agents: [{ id: "codex", name: "Codex", at_start: true, own_file: null, kept: false }],
      projects: [{ id: "shop", name: "Shop" }],
    };
    expect(whoText({}, l)).toBeNull();
    const w = setAgent(setProject(whoOf({}), "shop", false), "codex", false);
    expect(agentGets(w, "codex")).toBe(false);
    expect(whoText(w, l)).toBe("not in Shop, not for Codex");
    expect(whoText({ only_in: [] }, l)).toBe("only in no project");
  });
});
