import octopus from "@/octopus.svg";
import { cn } from "@/lib/utils";

/** The octopus. It says nothing that the name beside it does not. */
export function Logo({ height, className }: { height: number; className?: string }) {
  return <img src={octopus} alt="" draggable={false} style={{ height }} className={cn("shrink-0 select-none", className)} />;
}
