import { expect, it } from "vitest";
import { diagram } from "./diagram";

it("draws a diagram, and says what is wrong with one", async () => {
  const d = await diagram("flowchart LR\n  A[Start] --> B{Ready?}\n  B -->|yes| C[Done]\n");
  expect(d).toHaveProperty("svg");
  if (!("svg" in d)) return;
  expect(d.svg).toMatch(/^<svg/);
  expect(d.svg).toContain("Ready?");
  expect(d.width).toBeGreaterThan(50);
  const tag = /^<svg[^>]*>/.exec(d.svg)![0];
  expect(tag).toContain(` width="${d.width}" height="${d.height}"`);
  expect(tag.match(/\swidth=/g)).toHaveLength(1);
  expect(tag).not.toContain("max-width");
  expect(await diagram("flowchart LR\n  A[Start --> \n")).toHaveProperty("why");
  expect(await diagram("")).toHaveProperty("why");
  // The first one loads all of Mermaid, which a busy computer takes long for.
}, 30_000);

it("draws nothing that runs or that asks another computer for something", async () => {
  const d = await diagram(
    '%%{init: {"securityLevel": "loose"}}%%\nflowchart LR\n  A["<img src=x onerror=alert(1)>"] --> B\n  click A "javascript:alert(1)"\n  click B "https://example.com"\n  style B fill:url(https://example.com/x)\n',
  );
  const out = "svg" in d ? d.svg : "";
  expect(out).not.toMatch(/<(img|script|iframe|object)\b/i);
  expect(out).not.toMatch(/\son\w+\s*=/i);
  expect(out).not.toMatch(/javascript:/i);
});
