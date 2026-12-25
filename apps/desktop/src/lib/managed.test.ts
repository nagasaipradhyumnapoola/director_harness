import { describe, expect, it } from "vitest";
import type { Managed } from "@/lib/api";
import { limits } from "@/lib/managed";

const none: Managed["policy"] = {
  providers: null,
  agents: null,
  other_addresses: null,
  full_access: null,
  cloud: null,
  hosts: null,
  chat_services: null,
  contact: null,
};

describe("limits", () => {
  it("says nothing where all is allowed", () => {
    const m = { active: false, policy: { ...none, cloud: true } };
    expect(limits(m, "cloud")).toBeNull();
    expect(limits(m, "bots")).toBeNull();
    expect(limits(m, "providers")).toBeNull();
  });
  it("says only what is about the page, and whom to ask", () => {
    const policy = { ...none, cloud: false, hosts: false, agents: ["codex"], contact: "Sam" };
    const m = { active: true, policy };
    expect(limits(m, "cloud")).toBe(
      "The administrator of this computer does not allow keeping projects in the cloud or working on other machines. Ask Sam.",
    );
    expect(limits(m, "bots")).toBeNull();
    expect(limits(m, "providers")).toContain("agents other than codex");
  });
  it("says that agents stay out of other apps", () => {
    const m = { active: true, policy: { ...none, computer: false } };
    expect(limits(m, "computer")).toContain("agents in other apps and on phones");
    expect(limits(m, "plugins")).toBeNull();
  });
  it("says why nothing works", () => {
    expect(limits({ active: true, policy: none, broken: "cannot be used" }, "bots")).toBe("cannot be used");
  });
});
