import { type Tone, toneColor } from "@/lib/format";
import { cn } from "@/lib/utils";

// The signature "agent is alive" mark: a 3x3 grid of tiny rounded cells
// with bloom, colored by state. Each working tone has its own motion
// (column, diagonal, stair, pulse); still tones stay still.
const ORDER: Record<Tone, number[] | null> = {
  analyzing: [0, 3, 6, 1, 4, 7, 2, 5, 8],
  thinking: [0, 1, 3, 2, 4, 6, 5, 7, 8],
  creating: [6, 7, 3, 8, 4, 0, 5, 1, 2],
  shipping: [0, 0, 0, 0, 0, 0, 0, 0, 0],
  success: null,
  warning: null,
  danger: null,
  idle: null,
};

const STILL: Partial<Record<Tone, number[]>> = {
  success: [1, 3, 4, 5, 7],
  warning: [1, 4, 7],
  danger: [0, 2, 4, 6, 8],
  idle: [4],
};

export function PixelGlyph({ tone, size = 14, className }: { tone: Tone; size?: number; className?: string }) {
  const color = toneColor[tone];
  const order = ORDER[tone];
  const cell = Math.max(2, Math.round(size / 4));
  const gap = Math.max(1, Math.round((size - cell * 3) / 2));
  return (
    <span
      aria-hidden
      className={cn("inline-grid shrink-0", className)}
      style={{ gridTemplateColumns: `repeat(3, ${cell}px)`, gap }}
    >
      {Array.from({ length: 9 }, (_, i) => {
        const lit = order ? true : (STILL[tone] ?? []).includes(i);
        const delay = order ? (order.indexOf(i) * 110) % 990 : 0;
        return (
          <span
            key={i}
            style={{
              width: cell,
              height: cell,
              borderRadius: cell / 3,
              background: color,
              opacity: lit ? 1 : 0.14,
              boxShadow: lit ? `0 0 ${cell * 2}px ${color}` : "none",
              animation: order ? `cell 990ms ease-out ${delay}ms infinite` : undefined,
            }}
          />
        );
      })}
    </span>
  );
}

export function LiveDot({ tone, className }: { tone: Tone; className?: string }) {
  const c = toneColor[tone];
  return (
    <span
      aria-hidden
      className={cn("inline-block size-1.5 shrink-0 rounded-full", className)}
      style={{ background: c, boxShadow: `0 0 8px ${c}` }}
    />
  );
}
