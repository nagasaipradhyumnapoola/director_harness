import type { Managed } from "@/lib/api";

/** Where in the app the policy is said. */
export type Part = "cloud" | "bots" | "providers" | "plugins" | "computer";

/** What the administrator does not allow in `part`, or nothing. */
export function limits(m: Managed, part: Part): string | null {
  if (m.broken) return m.broken;
  const p = m.policy;
  const off: string[] = [];
  if (part === "cloud") {
    if (p.cloud === false) off.push("keeping projects in the cloud");
    if (p.hosts === false) off.push("working on other machines");
  }
  if (part === "bots" && p.chat_services === false) off.push("bots on Telegram, Slack and Discord");
  if (part === "computer" && p.computer === false) off.push("agents in other apps and on phones");
  if (part === "plugins" && p.plugins === false) off.push("plugins");
  if (part === "providers") {
    if (p.providers) off.push(p.providers.length ? `providers other than ${p.providers.join(", ")}` : "any provider");
    if (p.agents) off.push(p.agents.length ? `agents other than ${p.agents.join(", ")}` : "any agent program");
    if (p.other_addresses === false) off.push("providers at other addresses than their own");
    if (p.full_access === false) off.push("agents that work without asking");
  }
  if (off.length === 0) return null;
  const list = off.length > 1 ? `${off.slice(0, -1).join(", ")} or ${off[off.length - 1]}` : off[0];
  return `The administrator of this computer does not allow ${list}.${p.contact ? ` Ask ${p.contact}.` : ""}`;
}
