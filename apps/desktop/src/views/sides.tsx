import { MessageSquare, Plus, SquareTerminal } from "lucide-react";
import { useState } from "react";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import { IconButton, Tip } from "@/components/ui/tip";
import { chatters } from "@/lib/chat";
import { shortcut } from "@/lib/keys";
import { cn } from "@/lib/utils";
import { useGrid } from "@/views/tile";

/** The two ways to talk to an agent: one conversation, seen as a chat or in
 *  the agent's own terminal. */
export function Sides({
  now,
  name,
  why,
  onOther,
}: {
  now: "chat" | "terminal";
  name: string;
  /** Why it cannot go to the other side at the moment. */
  why?: string;
  onOther: () => Promise<void>;
}) {
  const { fail } = useGrid();
  const [busy, setBusy] = useState(false);
  const go = () => {
    if (why || busy) return;
    setBusy(true);
    void onOther()
      .catch(fail)
      .finally(() => setBusy(false));
  };
  const side = (is: "chat" | "terminal", text: string, tip: string, icon: React.ReactNode) => (
    <Tip text={now === is ? tip : (why ?? tip)}>
      <button
        type="button"
        role="radio"
        aria-checked={now === is}
        aria-disabled={now !== is && (!!why || busy)}
        aria-label={text}
        onClick={() => now !== is && go()}
        className={cn(
          "flex h-5 items-center gap-1 rounded-full px-1.5 text-[11px] text-text-3 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60 [&_svg]:size-3",
          // In a narrow tile there is only the way to the other side.
          now === is && "hidden bg-surface-3 text-text-1 @md:flex",
          now !== is && (why || busy) && "opacity-40 hover:text-text-3",
        )}
      >
        {icon}
        <span className="hidden @xl:inline">{text}</span>
      </button>
    </Tip>
  );
  return (
    <span
      role="radiogroup"
      aria-label={`How you talk to ${name}`}
      className="flex shrink-0 items-center rounded-full border border-line p-px"
    >
      {side("chat", "Chat", "Talk to it in a chat", <MessageSquare />)}
      {side("terminal", "Terminal", "Talk to it in its own terminal", <SquareTerminal />)}
    </span>
  );
}

/** Opens one more chat as a tab of this tile, at once. */
export function NewChat({ by, agent }: { by: string; agent?: string }) {
  const { talks, onLook, onChat } = useGrid();
  const [open, setOpen] = useState(false);
  const all = chatters(talks, agent);
  return (
    <DropdownMenu
      open={open}
      onOpenChange={(o) => {
        // One may have been installed since.
        if (o) onLook();
        setOpen(o);
      }}
    >
      <DropdownMenuTrigger asChild>
        <IconButton label="New chat" keys={shortcut("chat")} className="hidden @sm:grid">
          <Plus />
        </IconButton>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuLabel>New chat in a tab here</DropdownMenuLabel>
        {all.map((a) => (
          <DropdownMenuItem key={a.id} onSelect={() => onChat(a.id, by)}>
            <MessageSquare /> {a.name}
          </DropdownMenuItem>
        ))}
        {!all.length && <DropdownMenuItem disabled>No agent that can chat is installed</DropdownMenuItem>}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
