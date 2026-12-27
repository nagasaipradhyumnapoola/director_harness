import * as DialogPrimitive from "@radix-ui/react-dialog";
import { X } from "lucide-react";
import * as React from "react";
import { goBack, openedFrom } from "@/lib/focus";
import { cn } from "@/lib/utils";

export const Dialog = DialogPrimitive.Root;
export const DialogClose = DialogPrimitive.Close;

/** Keeps where the keys went before the dialog: what is in it may take them as
 *  soon as it is there. */
function Before({ to }: { to: React.RefObject<Element | null> }) {
  const [el] = React.useState(() => document.activeElement);
  React.useLayoutEffect(() => {
    to.current = el;
  }, [el, to]);
  return null;
}

export function DialogContent({
  className,
  children,
  onCloseAutoFocus,
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Content>) {
  const before = React.useRef<Element | null>(null);
  // Radix says nothing of the opening when a field in it took the keys.
  const here = React.useCallback((el: Element | null) => {
    if (el) openedFrom(el, before.current);
  }, []);
  return (
    <DialogPrimitive.Portal>
      <DialogPrimitive.Overlay className="fixed inset-0 z-50 bg-black/60" />
      <DialogPrimitive.Content
        className={cn(
          "fixed left-1/2 top-1/2 z-50 flex max-h-[85vh] w-[min(640px,92vw)] -translate-x-1/2 -translate-y-1/2 flex-col gap-4 rounded-[18px] border border-line-strong bg-surface-2 p-5 shadow-[var(--shadow-float)] outline-none",
          className,
        )}
        ref={here}
        // Radix gives the keys to the button that belongs to a dialog, and
        // none does here.
        onCloseAutoFocus={(e) => {
          onCloseAutoFocus?.(e);
          if (e.defaultPrevented) return;
          e.preventDefault();
          goBack(e.target as Element);
        }}
        {...props}
      >
        <Before to={before} />
        {children}
        <DialogPrimitive.Close className="absolute right-4 top-4 rounded-full p-1 text-text-3 hover:bg-surface-3 hover:text-text-1">
          <X className="size-4" />
          <span className="sr-only">Close</span>
        </DialogPrimitive.Close>
      </DialogPrimitive.Content>
    </DialogPrimitive.Portal>
  );
}

export const DialogTitle = ({ className, ...p }: React.ComponentProps<typeof DialogPrimitive.Title>) => (
  <DialogPrimitive.Title className={cn("break-words pr-8 text-[15px] font-semibold text-text-1", className)} {...p} />
);
export const DialogDescription = ({ className, ...p }: React.ComponentProps<typeof DialogPrimitive.Description>) => (
  <DialogPrimitive.Description className={cn("text-[13px] text-text-2", className)} {...p} />
);
