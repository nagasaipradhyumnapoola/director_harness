import { describe, expect, it } from "vitest";
import { type SshAsk, fingerprint, sshTitle, wantsSignIn } from "@/lib/ssh";

const ask = (question: SshAsk["question"]): SshAsk => ({ id: 1, host: "box", question, prompt: "", again: false });

describe("what ssh asks", () => {
  it("offers to sign in only where that may help", () => {
    expect(wantsSignIn("cannot reach box: Permission denied. … with `director host sign-in box`.")).toBe(true);
    expect(wantsSignIn("cannot reach box: Connection refused")).toBe(false);
  });
  it("finds the fingerprint to compare", () => {
    const text =
      "The authenticity of host 'box (10.0.0.2)' can't be established.\nED25519 key fingerprint is SHA256:abc+/DEF012.\nAre you sure (yes/no/[fingerprint])?";
    expect(fingerprint(text)).toBe("SHA256:abc+/DEF012");
    expect(fingerprint("Password:")).toBeNull();
  });
  it("names the machine in each title", () => {
    for (const q of ["trust", "confirm", "notice", "password", "once"] as const) expect(sshTitle(ask(q))).toContain("box");
  });
});
