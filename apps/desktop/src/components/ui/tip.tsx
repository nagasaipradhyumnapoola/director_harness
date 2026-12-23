import * as Tooltip from "@radix-ui/react-tooltip";
import * as React from "react";
import { cn } from "@/lib/utils";

export const TipProvider = Tooltip.Provider;

/** What a control without words does, and its shortcut. */
export function Tip({
  text,
  keys,
  side = "bottom",
  children,
}: {
  text: string;
  keys?: string;
  side?: "top" | "right" | "bottom" | "left";
  children: React.ReactElement;
}) {
  return (
    <Tooltip.Root>
      <Tooltip.Trigger asChild>{children}</Tooltip.Trigger>
      <Tooltip.Portal>
        <Tooltip.Content
          side={side}
          sideOffset={6}
          collisionPadding={8}
          className="z-50 flex max-w-80 items-center gap-2 rounded-[8px] border border-line-strong bg-surface-3 px-2 py-1 text-[12px] text-text-1 shadow-[var(--shadow-float)]"
        >
          {text}
          {keys && <kbd className="font-mono text-[11px] text-text-3">{keys}</kbd>}
        </Tooltip.Content>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}

/** A small round button that is only an icon. */
export const IconButton = React.forwardRef<
  HTMLButtonElement,
  React.ButtonHTMLAttributes<HTMLButtonElement> & { label: string; keys?: string; side?: "top" | "right" | "bottom" }
>(({ label, keys, side, className, ...p }, ref) => (
  <Tip text={label} keys={keys} side={side}>
    <button
      ref={ref}
      type="button"
      aria-label={label}
      className={cn(
        "grid size-7 shrink-0 place-items-center rounded-full text-text-3 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60 disabled:pointer-events-none disabled:opacity-40 [&_svg]:size-3.5",
        className,
      )}
      {...p}
    />
  </Tip>
));
IconButton.displayName = "IconButton";
