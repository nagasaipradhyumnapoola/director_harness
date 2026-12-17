import type { Recipe, Secret } from "@/lib/api";

/** What the recipe asks of a machine itself, as lines to show. What it
 *  leaves open is left out. */
export function machineNeeds(r: Recipe): string[] {
  const out: string[] = [];
  const os: Record<string, string> = { linux: "Linux", macos: "macOS", windows: "Windows" };
  if (r.os.length) out.push(r.os.map((o) => os[o] ?? o).join(" or "));
  if (r.arch.length) out.push(r.arch.join(" or "));
  if (r.cpus) out.push(`${r.cpus} ${r.cpus === 1 ? "processor" : "processors"}`);
  if (r.memory_mb) out.push(`${size(r.memory_mb)} memory`);
  if (r.disk_mb) out.push(`${size(r.disk_mb)} free disk`);
  if (r.gpu) out.push("an NVIDIA GPU");
  return out;
}

function size(mb: number): string {
  return mb >= 1024 && mb % 1024 === 0 ? `${mb / 1024} GB` : `${mb} MB`;
}

/** How a tool's version reads: `*` is any. Other text stays as it is. */
export function toolVersion(v: string): string {
  if (v === "*") return "any version";
  return v.startsWith(">=") ? `${v.slice(2).trim()} or newer` : v;
}

/** Where setup can run: here, or a machine the project was deployed to. */
export function canSetUp(host: string | null, deployed: string[]): boolean {
  return host === null || deployed.includes(host);
}

export type SecretChoice = {
  name: string;
  /** Whether it can be handed to the setup there. */
  available: boolean;
  /** Why not, when it cannot. */
  why?: string;
};

/** The secrets the recipe asks for, and which of them the user may hand
 *  over: the project must have it, and on another machine it must be one
 *  that may leave this computer. The recipe only asks; the user decides. */
export function secretChoices(asked: string[], mine: Secret[], onMachine: boolean): SecretChoice[] {
  return asked.map((name) => {
    const s = mine.find((m) => m.name === name);
    if (!s) return { name, available: false, why: "the project has no such secret" };
    if (onMachine && !s.machines) return { name, available: false, why: "it may not leave this computer" };
    return { name, available: true };
  });
}
