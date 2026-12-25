import { describe, expect, it } from "vitest";
import type { CloudJob, CloudStatus, CloudView, MachineRow } from "./api";
import { acceptable, ending, forInput, heading, jobLook, known, money, phoneLook, relationLook, runsOn, setupSteps, shownPath, size, spentOn, split, syncChoice, syncValue, typedPrice, unsynced, validName } from "./cloud";

type Connected = Extract<CloudView, { connected: true }>;

const view = (s: Partial<CloudStatus> | null, more: Partial<Connected> = {}): Connected => ({
  connected: true,
  config: { storage: { kind: "folder", path: "/nas" }, device: "laptop", sync: "manual" },
  status: s && {
    local_version: "a",
    cloud_version: "a",
    cloud_seq: 1,
    cloud_pushed_by: "laptop",
    relation: "in sync",
    unsaved_changes: 0,
    jobs: 0,
    runtimes: [],
    ...s,
  },
  error: null,
  deployments: [],
  last_auto_push: null,
  live: { phones: [], now: null },
  ...more,
});

describe("model costs", () => {
  it("says what was used and what is not known", () => {
    const part = { so_far: 1.5, count: 1, without_cost: 0 };
    expect(spentOn([{ ...part, what: "runs" }, { ...part, what: "advisor", count: 12 }])).toBe("1 run, 12 Advisor calls");
    expect(known(part)).toBe("$1.50");
    expect(known({ so_far: 0, count: 3, without_cost: 3 })).toBe("not known");
    expect(known({ so_far: 1.5, count: 3, without_cost: 1 })).toBe("at least $1.50");
  });
  it("takes a price only when it is one", () => {
    expect(typedPrice("3", "15", "0.3")).toEqual({ input_per_mtok: 3, output_per_mtok: 15, cached_input_per_mtok: 0.3 });
    expect(typedPrice("0", "0", "")).toEqual({ input_per_mtok: 0, output_per_mtok: 0, cached_input_per_mtok: null });
    const wrong: [string, string, string][] = [["", "1", ""], ["1", "", ""], ["-1", "1", ""], ["1", "x", ""], ["1", "1", "x"]];
    for (const w of wrong) expect(typedPrice(...w)).toBe(null);
  });
});

describe("when a project is uploaded", () => {
  const config = { storage: { kind: "folder", path: "/nas" }, device: "laptop", sync: "manual" } as const;
  it("shows what is set", () => {
    expect(syncValue(config)).toBe("");
    expect(syncValue({ ...config, sync: "interval", every_minutes: 15 })).toBe("15");
    expect(syncValue({ ...config, sync: "verified" })).toBe("verified");
  });
  it("sends what was chosen", () => {
    expect(syncChoice("").when).toBe(null);
    expect(syncChoice("30").when).toBe(30);
    expect(syncChoice("verified").when).toBe("verified");
    expect(syncChoice("done").when).toBe("done");
    expect(syncChoice("changes").when).toBe("changes");
    expect(syncValue({ ...config, sync: "done" })).toBe("done");
    expect(syncValue({ ...config, sync: "changes", changes: { files: 10, quiet_minutes: 2 } })).toBe("changes");
  });
});

describe("unsynced", () => {
  it("says whether a phone reaches this computer", () => {
    const now = { state: "ready" as const, phones: ["phone"], problem: null };
    expect(phoneLook("phone", now).label).toBe("Connected now");
    expect(phoneLook("tablet", now).label).toBe("Can connect");
    expect(phoneLook("phone", { state: "away", phones: [], problem: "no answer" }).label).toBe("Relay not reached");
    expect(phoneLook("phone", null).label).toBe("Connecting to the relay");
  });

  it("reminds only about work the cloud does not have", () => {
    expect(unsynced({ connected: false })).toBe(false);
    expect(unsynced(view({}))).toBe(false);
    expect(unsynced(view({ relation: "behind" }))).toBe(false);
    expect(unsynced(view({ unsaved_changes: 1 }))).toBe(true);
    expect(unsynced(view({ relation: "behind", unsaved_changes: 1 }))).toBe(true);
    for (const relation of ["cloud empty", "ahead", "diverged"] as const)
      expect(unsynced(view({ relation }))).toBe(true);
  });
  it("does not call work safe when the storage did not answer", () => {
    expect(unsynced(view(null))).toBe(true);
    expect(relationLook(view(null, { error: "no route" })).hint).toBe("no route");
  });
});

describe("relationLook", () => {
  it("is green only when nothing is waiting", () => {
    expect(relationLook(view({})).tone).toBe("success");
    expect(relationLook(view({ unsaved_changes: 2 })).tone).toBe("warning");
    expect(relationLook(view({ unsaved_changes: 1 })).hint).toContain("1 file changed");
  });
});

describe("setupSteps", () => {
  const done = (v: CloudView) => setupSteps(v).map((s) => s.done);
  it("follows what exists", () => {
    expect(done({ connected: false })).toEqual([false, false, false, false]);
    expect(done(view({ cloud_version: null, relation: "cloud empty" }))).toEqual([true, false, false, false]);
    expect(done(view({ jobs: 1 }, { deployments: [{ host: "box", id: "x", dir: "/w" }] }))).toEqual([
      true,
      true,
      true,
      true,
    ]);
  });
});

describe("jobLook", () => {
  const job = (more: Partial<CloudJob>): CloudJob => ({
    job: { id: "1", objective: "x", created_by: "phone", created_at: "" },
    lease: null,
    result: null,
    ...more,
  });
  const at = Date.parse("2026-12-16T12:00:00Z");
  it("does not show an expired lease as working", () => {
    const lease = { holder: "box", expires_at: "2026-12-16T12:01:00Z" };
    expect(jobLook(job({ lease }), at).label).toBe("Working on box");
    expect(jobLook(job({ lease }), at + 120_000).label).toBe("Waiting for a machine");
  });
  it("shows a limited result as limited", () => {
    const result = {
      holder: "box",
      state: "COMPLETED_WITH_LIMITATIONS",
      summary: "",
      version: null,
      finished_at: "",
      cost_usd: null,
    };
    expect(jobLook(job({ result }), at).tone).toBe("warning");
  });
});

describe("prices and sizes", () => {
  it("accepts exactly what was shown", () => {
    const p = (monthly: number) => ({ hourly: 0, monthly, currency: "EUR" });
    expect(acceptable(p(5.6))).toBe(5.6);
    expect(acceptable(p(5.601))).toBe(5.61);
    expect(acceptable(p(4.35))).toBe(4.35);
    expect(money(5.6, "EUR")).toBe("€5.60");
    expect(money(5.6, "CHF")).toBe("5.60 CHF");
  });
  it("does not make up a forecast", () => {
    expect(heading({ so_far: 1, by_end: 12.345 }, "USD")).toBe("about $12.35 by the end of the month");
    expect(heading({ so_far: 1, by_end: 12 }, "USD", true)).toBe("at least $12.00 by the end of the month");
    expect(heading({ so_far: 1, by_end: null }, "USD")).toBe("too early to tell for the whole month");
  });
  it("reads bytes", () => {
    expect([0, 900, 2048, 5_000_000].map(size)).toEqual(["0 B", "900 B", "2.0 KB", "4.8 MB"]);
  });
  it("shows Windows paths the way people write them", () => {
    expect(shownPath(String.raw`\\?\C:\work`)).toBe(String.raw`C:\work`);
    expect(shownPath(String.raw`\\?\UNC\nas\share`)).toBe(String.raw`\\nas\share`);
    expect(shownPath("/mnt/nas")).toBe("/mnt/nas");
  });
  it("knows a usable machine name", () => {
    expect(["box", "a", "my-box-2"].every(validName)).toBe(true);
    expect(["", "-a", "a-", "Box", "a b", "x".repeat(41)].some(validName)).toBe(false);
  });
});

describe("a machine that is deleted at a chosen time", () => {
  const now = new Date("2026-12-16T12:00:00Z");
  const row = (o: Partial<MachineRow>): MachineRow => ({
    name: "box", provider: "hetzner", size: "cx23", region: "fsn1", address: null, state: "running",
    requested_at: "2026-12-16T00:00:00Z", deleted_at: null, price: { hourly: 0.01, monthly: 5, currency: "EUR" },
    estimated_cost: 0.12, delete_at: null, delete_anyway: false, note: null, ...o,
  });
  it("says when, and warns near the end", () => {
    expect(ending(row({}), now)).toBeNull();
    expect(ending(row({ delete_at: "2026-12-17T12:00:00Z" }), now)?.tone).toBe("idle");
    expect(ending(row({ delete_at: "2026-12-16T12:39:30Z" }), now)).toEqual({ tone: "warning", text: "Will be deleted in 40 min" });
    expect(ending(row({ delete_at: "2026-12-16T11:59:00Z" }), now)?.tone).toBe("warning");
  });
  it("says why it was kept", () => {
    const e = ending(row({ delete_at: "2026-12-16T11:00:00Z", note: "a runtime's task is running there" }), now);
    expect(e?.tone).toBe("warning");
    expect(e?.text).toContain("still charged: a runtime's task");
  });
  it("shows one that went at its time for two days", () => {
    const ended = row({ delete_at: "2026-12-16T10:00:00Z", deleted_at: "2026-12-16T10:00:20Z" });
    const old = row({ delete_at: "2026-12-13T10:00:00Z", deleted_at: "2026-12-13T10:00:20Z" });
    const byHand = row({ deleted_at: "2026-12-16T10:00:00Z" });
    const live = row({});
    expect(split([ended, old, byHand, live], now)).toEqual({ live: [live], ended: [ended] });
  });
  it("knows the runtime of a host, also on a copy of a machine", () => {
    expect(runsOn("box", "box")).toBe(true);
    expect(runsOn("box-0a1b2c3d", "box")).toBe(true);
    expect(runsOn("box-two", "box")).toBe(false);
    expect(runsOn("boxer", "box")).toBe(false);
  });
  it("gives an input the time on this clock", () => {
    expect(forInput(new Date(2026, 0, 5, 7, 3))).toBe("2026-01-05T07:03");
    expect(new Date(forInput(new Date(2026, 0, 5, 7, 3)))).toEqual(new Date(2026, 0, 5, 7, 3));
  });
});
