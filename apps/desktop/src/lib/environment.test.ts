import { describe, expect, it } from "vitest";
import type { Recipe, Secret } from "@/lib/api";
import { canSetUp, machineNeeds, secretChoices, toolVersion } from "@/lib/environment";

const empty: Recipe = {
  os: [],
  arch: [],
  cpus: 0,
  memory_mb: 0,
  disk_mb: 0,
  gpu: false,
  ports: [],
  secrets: [],
  setup: [],
  start: null,
  image: null,
  tools: {},
  env: {},
};

describe("environment", () => {
  it("names only what the recipe asks of a machine", () => {
    expect(machineNeeds(empty)).toEqual([]);
    const r = { ...empty, os: ["linux", "macos"], cpus: 1, memory_mb: 4096, disk_mb: 1500, gpu: true };
    expect(machineNeeds(r)).toEqual(["Linux or macOS", "1 processor", "4 GB memory", "1500 MB free disk", "an NVIDIA GPU"]);
  });

  it("reads versions as a person would", () => {
    expect(toolVersion("*")).toBe("any version");
    expect(toolVersion(">= 1.89")).toBe("1.89 or newer");
    expect(toolVersion("20")).toBe("20");
    expect(toolVersion("linux or macos")).toBe("linux or macos");
  });

  it("sets up only where the project is", () => {
    expect(canSetUp(null, [])).toBe(true);
    expect(canSetUp("box", ["other"])).toBe(false);
    expect(canSetUp("box", ["box"])).toBe(true);
  });

  it("offers only secrets that exist and may go where setup runs", () => {
    const mine: Secret[] = [
      { name: "HERE_ONLY", agents: false, checks: false, machines: false },
      { name: "ANYWHERE", agents: false, checks: true, machines: true },
    ];
    const asked = ["HERE_ONLY", "ANYWHERE", "MISSING"];
    expect(secretChoices(asked, mine, false).map((c) => c.available)).toEqual([true, true, false]);
    const there = secretChoices(asked, mine, true);
    expect(there.map((c) => c.available)).toEqual([false, true, false]);
    expect(there[0]?.why).toContain("may not leave");
    expect(there[2]?.why).toContain("no such secret");
  });
});
