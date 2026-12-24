import * as React from "react";
import { cn } from "@/lib/utils";

export const Input = React.forwardRef<HTMLInputElement, React.InputHTMLAttributes<HTMLInputElement>>(
  ({ className, ...props }, ref) => (
    <input
      ref={ref}
      className={cn(
        "h-8 w-full rounded-[8px] border border-line bg-surface-3 px-2.5 text-[13px] text-text-1 placeholder:text-text-3 outline-none transition-colors focus:border-line-strong",
        className,
      )}
      {...props}
    />
  ),
);
Input.displayName = "Input";

export const Textarea = React.forwardRef<HTMLTextAreaElement, React.TextareaHTMLAttributes<HTMLTextAreaElement>>(
  ({ className, ...props }, ref) => (
    <textarea
      ref={ref}
      className={cn(
        "w-full shrink-0 resize-none rounded-[12px] border border-line bg-surface-3 px-3 py-2.5 text-[13px] leading-relaxed text-text-1 placeholder:text-text-3 outline-none transition-colors focus:border-line-strong",
        className,
      )}
      {...props}
    />
  ),
);
Textarea.displayName = "Textarea";
