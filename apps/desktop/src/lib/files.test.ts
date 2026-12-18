import { describe, expect, it } from "vitest";
import { asText, badName, crumbs, gitLook, join, MAX_SHOWN, size, split } from "./files";

describe("files", () => {
  it("walks from the project down to a folder", () => {
    expect(join("", "src")).toBe("src");
    expect(join("src", "a b")).toBe("src/a b");
    expect(crumbs("")).toEqual([]);
    expect(crumbs("src/a b")).toEqual([
      { name: "src", path: "src" },
      { name: "a b", path: "src/a b" },
    ]);
  });

  it("shows text, and nothing that only looks like it", () => {
    expect(asText(new TextEncoder().encode("café\n"))).toEqual({ text: "café\n" });
    expect(asText(new Uint8Array([0xff, 0xfe, 0x41]))).toHaveProperty("why");
    expect(asText(new Uint8Array([0x41, 0, 0x42]))).toHaveProperty("why");
    expect(asText(new Uint8Array(MAX_SHOWN + 1).fill(65))).toHaveProperty("why");
  });

  it("writes sizes for people", () => {
    expect([0, 1023, 1536, 20 * 1024, 5 * 1024 * 1024].map(size)).toEqual(["0 B", "1023 B", "1.5 KB", "20 KB", "5.0 MB"]);
  });
});

describe("names", () => {
  it("splits a path into its folder and name", () => {
    expect(split("a/b/c.txt")).toEqual({ dir: "a/b", name: "c.txt" });
    expect(split("c.txt")).toEqual({ dir: "", name: "c.txt" });
  });

  it("refuses what cannot be a name in one folder", () => {
    for (const n of ["", " ", ".", "..", "a/b", "a\\b", " a"]) expect(badName(n)).not.toBeNull();
    expect(badName("new name.txt")).toBeNull();
  });
});

describe("git", () => {
  it("colours only what git knows something about, with a word for it", () => {
    expect(gitLook(undefined)).toBeNull();
    expect(gitLook("modified")).toEqual({ tone: "text-warning", word: "changed" });
    expect(gitLook("conflict")?.tone).toBe("text-danger");
    expect(gitLook("untracked")?.word).toBe("new");
    expect(gitLook("ignored")?.tone).toBe("text-text-3");
  });
});
