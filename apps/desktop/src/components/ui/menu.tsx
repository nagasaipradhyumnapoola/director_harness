import * as Menu from "@radix-ui/react-dropdown-menu";
import { Check } from "lucide-react";
import * as React from "react";
import { cn } from "@/lib/utils";

// shadcn/ui DropdownMenu, restyled to the brief's tokens.
export const DropdownMenu = Menu.Root;
export const DropdownMenuTrigger = Menu.Trigger;

export function DropdownMenuContent({ className, ...p }: React.ComponentProps<typeof Menu.Content>) {
  return (
    <Menu.Portal>
      <Menu.Content
        sideOffset={6}
        collisionPadding={8}
        className={cn(
          "z-50 max-h-[var(--radix-dropdown-menu-content-available-height)] min-w-48 max-w-[min(22rem,calc(100vw-16px))] overflow-y-auto rounded-[12px] border border-line-strong bg-surface-2 p-1 shadow-[var(--shadow-float)] outline-none",
          className,
        )}
        {...p}
      />
    </Menu.Portal>
  );
}

const row =
  "flex h-8 cursor-default select-none items-center gap-2.5 rounded-[8px] px-2.5 text-[13px] text-text-2 outline-none data-[highlighted]:bg-surface-3 data-[highlighted]:text-text-1 data-[disabled]:opacity-40 [&_svg]:size-4 [&_svg]:shrink-0";

export function DropdownMenuItem({
  className,
  danger,
  ...p
}: React.ComponentProps<typeof Menu.Item> & { danger?: boolean }) {
  return (
    <Menu.Item className={cn(row, danger && "text-danger data-[highlighted]:text-danger", className)} {...p} />
  );
}

/** One of a few choices; the chosen one has the mark. */
export function DropdownMenuChoice({
  chosen,
  children,
  className,
  ...p
}: React.ComponentProps<typeof Menu.Item> & { chosen: boolean }) {
  return (
    <Menu.Item role="menuitemradio" aria-checked={chosen} className={cn(row, chosen && "text-text-1", className)} {...p}>
      <span className="min-w-0 flex-1 truncate">{children}</span>
      {chosen && <Check />}
    </Menu.Item>
  );
}

export const DropdownMenuLabel = ({ className, ...p }: React.ComponentProps<typeof Menu.Label>) => (
  <Menu.Label className={cn("px-2.5 pb-1 pt-2 text-[11px] text-text-3", className)} {...p} />
);
export const DropdownMenuSeparator = () => <Menu.Separator className="my-1 h-px bg-line" />;
