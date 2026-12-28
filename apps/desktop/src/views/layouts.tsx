import { LayoutDashboard, X } from "lucide-react";
import { useState } from "react";
import { Field, Shell } from "@/components/form";
import { DropdownMenuItem, DropdownMenuSeparator } from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import { LAYOUTS_KEY, type Layout, type NamedLayout, arranged, readLayouts, withLayout } from "@/lib/grid";

const saved = () => readLayouts(localStorage.getItem(LAYOUTS_KEY));
const keep = (all: NamedLayout[]) => localStorage.setItem(LAYOUTS_KEY, JSON.stringify(all));

/** In the menu of the grid: the arrangements that have a name. */
export function LayoutItems({
  project,
  layout,
  onLayout,
  onName,
}: {
  project: string;
  layout: Layout;
  onLayout: (l: Layout) => void;
  onName: () => void;
}) {
  const all = saved();
  return (
    <>
      <DropdownMenuSeparator />
      {all.map((l) => (
        <DropdownMenuItem key={l.name} onSelect={() => onLayout(arranged(layout, l, project))}>
          <LayoutDashboard /> {l.name}
        </DropdownMenuItem>
      ))}
      <DropdownMenuItem onSelect={onName}>
        <LayoutDashboard /> Named arrangements
      </DropdownMenuItem>
    </>
  );
}

/** Gives the arrangement a name, and forgets others. */
export function LayoutsDialog({ project, layout, onClose }: { project: string; layout: Layout; onClose: () => void }) {
  const [all, setAll] = useState(saved);
  const [name, setName] = useState("");
  const change = (next: NamedLayout[]) => {
    keep(next);
    setAll(next);
  };
  return (
    <Shell
      title="Named arrangements"
      text="Each keeps how many tiles are side by side and how wide they are, for every project. In this project it also keeps who is where."
      action="Save"
      disabled={!name.trim()}
      onAction={() => {
        change(withLayout(saved(), { name: name.trim(), project, layout }));
        onClose();
      }}
      onClose={onClose}
    >
      <Field
        label="Name"
        value={name}
        autoFocus
        maxLength={40}
        onChange={(e) => setName(e.target.value)}
        hint={all.some((l) => l.name === name.trim()) ? "The one of this name gives way to it." : undefined}
      />
      {all.map((l) => (
        <div key={l.name} className="flex items-center gap-2 text-[13px] text-text-1">
          <span className="min-w-0 flex-1 truncate">{l.name}</span>
          <IconButton label={`Forget ${l.name}`} onClick={() => change(saved().filter((x) => x.name !== l.name))}>
            <X />
          </IconButton>
        </div>
      ))}
    </Shell>
  );
}
