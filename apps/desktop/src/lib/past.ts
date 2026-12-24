/** A past conversation in the list, wherever it was found. */
export interface Row {
  key: string;
  title: string;
  agent: string;
  folder: string | null;
  project: { id: string; name: string } | null;
  at: string | null;
}

export const GROUPS = [
  { id: "", label: "By time" },
  { id: "project", label: "By project" },
  { id: "folder", label: "By folder" },
  { id: "agent", label: "By agent" },
] as const;
export type Grouping = (typeof GROUPS)[number]["id"];

const when = (r: Row) => (r.at && Date.parse(r.at)) || 0;

/** The rows newest first, in groups with the newest group first. */
export function grouped<T extends Row>(rows: T[], by: Grouping): { name: string; rows: T[] }[] {
  const name = (r: T) =>
    by === "project"
      ? (r.project?.name ?? "In no project")
      : by === "folder"
        ? (r.folder ?? "Folder not known")
        : by === "agent"
          ? r.agent
          : "";
  // Two projects may have the same name.
  const key = (r: T) => (by === "project" ? (r.project?.id ?? "") : name(r));
  const out = new Map<string, { name: string; rows: T[] }>();
  for (const r of [...rows].sort((a, b) => when(b) - when(a))) {
    const g = out.get(key(r));
    if (g) g.rows.push(r);
    else out.set(key(r), { name: name(r), rows: [r] });
  }
  return [...out.values()];
}

/** Whether all the words are in its title, folder or project. */
export function has(r: Row, q: string): boolean {
  const all = `${r.title} ${r.folder ?? ""} ${r.project?.name ?? ""}`.toLowerCase();
  return q
    .toLowerCase()
    .split(/\s+/)
    .every((w) => all.includes(w));
}
