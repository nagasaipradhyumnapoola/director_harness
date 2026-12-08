# director_harness — UI Style Prompt

> Visual language only. Use this as the system prompt / brief for any UI work on director_harness.
> UX (flows, information architecture) is decided separately — see "UX principles" at the end for the guardrails.

## What we are building

director_harness is a next-gen, all-in-one harness for vibe coders: one desktop surface where several AI coding agents work in parallel and the user directs them, like a film director running a set.
**Orca is the UI and interaction inspiration** (layout, component conventions, chat, palettes, review loop) — see [ORCA_UI_REFERENCE.md](ORCA_UI_REFERENCE.md). It is not a feature checklist. The visual style (colour, shape, density) comes from this brief and the user's reference images; inspired by Orca, never a copy of it.

## Style in one paragraph

Dark-first, calm, dense-but-quiet. Near-black canvas, softly lifted surfaces, hairline borders, big rounded corners. Monochrome by default; color appears only to mean something (agent state, status, one highlighted data point). Numbers are large and confident, labels are small and muted. Live things glow a little; idle things stay still. Tactile pill controls. Pixel / dot-matrix motifs for "the machine is working". Everything feels like a well-made macOS widget, not a web admin template.

## Building blocks

- **Component library:** shadcn/ui (Radix + Tailwind). Restyle tokens; do not invent bespoke primitives when a shadcn one exists.
- **Font:** Geist Sans for UI, Geist Mono for paths, file names, commands, token counts, timers. Tabular numerals everywhere numbers change.
- **Icons:** Lucide, 16px in chrome, 1.5px stroke, muted color; icons sit in a small rounded "chip" (surface-3, radius 8) when they lead a row.

## Tokens

| Token | Value | Use |
|---|---|---|
| `bg` | `#0A0A0B` | app canvas |
| `surface-1` | `#111113` | sidebars, rails |
| `surface-2` | `#17171A` | cards, panels |
| `surface-3` | `#1F1F23` | raised: active tab pill, icon chips, inputs |
| `border` | `rgba(255,255,255,0.06)` | default hairline |
| `border-strong` | `rgba(255,255,255,0.10)` | hover, focused card |
| `text-1` | `#F4F4F5` | titles, numbers |
| `text-2` | `#A1A1AA` | body, labels |
| `text-3` | `#71717A` | meta lines, timestamps, section headers |

**Agent-state colors** (from the pixel loaders — each state owns one hue, used for glyph + glow only, never for big fills):

| State | Hex | Glyph motion |
|---|---|---|
| Analyzing / reading | `#F5A524` amber | cells light up down a column |
| Thinking | `#8B9CFF` periwinkle | diagonal sweep |
| Creating / editing | `#F472B6` pink | stair-step build |
| Shipping / posting | `#FACC15` gold | full 3×3 grid pulses |

**Status colors:** success `#34D399`, warning `#FBBF24`, danger `#F87171`, info / primary action `#3B82F6`. Live indicator = 6px dot with soft glow (`box-shadow: 0 0 8px currentColor`).

**Radius:** 8 controls · 12 cards · 16–20 panels & widgets · full for pills/segmented controls.
**Spacing:** 4px grid; cards pad 16–20; rows 36–40px tall; generous gaps between groups, tight inside them.
**Elevation:** almost none. Separate by surface step + hairline, not shadows. Only floating layers (island, popovers, command palette) get a soft wide shadow `0 12px 40px rgba(0,0,0,0.5)`.
**Motion:** 150–220ms, ease-out; spring for the island. No bouncing cards, no parallax.

## Patterns lifted from the references (UI only)

1. **Pixel-glyph loaders** — a 3×3 grid of tiny rounded squares with bloom, colored by agent state, beside a one-word verb ("Thinking"). This is our signature "agent is alive" mark.
2. **Status island** — black capsule fused to the top edge of the window with concave "shoulder" corners (like a notch). Line 1: last action in `text-3` mono (`Read app-sidebar.tsx · 219 lines`). Line 2: pixel glyph + state verb in `text-1`. Hugs content, max ~420px.
3. **Three-pane shell** — icon+label sidebar (`surface-1`) → contextual secondary nav with tree, counts and status marks → main content → optional right rail of small fact cards.
4. **Activity timeline** — grouped by day; left column date + relative time in `text-3`; icon chip; title in `text-1`; one muted meta line. AI-generated items get a faint blue tint + spark icon so they read as "the machine did this".
5. **Count badges & status marks** — tiny rounded counts (`6/10`, `17`); green check circle = done, amber number = needs attention, red number = blocked.
6. **Segmented pills** — pill track (`surface-1`), active segment raised (`surface-3`) with a small glowing dot or colored icon as the active cue. Text-only variant with a green dot under the active label for top-level nav.
7. **Stat cards** — label + icon chip top-left, big number, delta in green/red with arrow, "vs last run" in `text-3`.
8. **Charts** — muted gray bars/lines; only the selected or current point gets the accent + tooltip. Sparklines inside cards; ring gauges for quotas.
9. **Widget density** — macOS-widget style tiles: one idea per tile, rings for progress, dot-matrix for time/usage history, flip/tabular digits for timers.
10. **Key–value rails** — label in `text-3` left, value in `text-1` right, no borders between rows.
11. **Floating bottom bar (mobile/compact)** — pill dock with icons only.

## The status island (cross-tab agent awareness)

A toggleable, always-visible island that follows the user across every tab and view so they never miss an agent that needs them.

**Decided (2026-12-08): it is an always-on-top mini window**, not only an in-app element. It floats over every app on the desktop (browser, Figma, editor), pinned to the top-centre of the active screen like a notch. Inside director_harness it docks to the window's top edge; outside, it detaches and stays on top. The toggle turns it off entirely or limits it to "only when an agent needs me".

- **Collapsed / idle:** small black capsule, single pixel glyph or count of running agents.
- **Working:** two-line layout (last action + glyph & verb). Several agents → stacked mini-glyphs, cycles the most recent one.
- **Needs you:** island widens, glyph turns warning amber, text states the ask ("Agent *auth-fix* needs permission to run `npm install`"), with inline shadcn `Button`s (primary + ghost). Gentle pulse, no shaking.
- **Limit hit / error:** danger red glyph, plain-language reason ("Usage limit reached · resets 14:00"), one action.
- **Done:** green dot, "auth-fix finished · 4 files changed", auto-collapses after a few seconds.
- **Hover/click → expands** into a list: one row per agent (glyph, name, worktree/branch in mono, state verb, elapsed timer, jump button).
- Priority order when several fire: needs-permission > limit/error > done > working.

## Don'ts
- No ASCII art or ASCII effects anywhere (decided 2026-12-08).
- No rainbow dashboards: color only where it carries meaning.
- No heavy glassmorphism, neon gradients, or drop-shadow stacks.
- No emoji in chrome. No pure-white surfaces (exception: the secondary button style may be white-on-dark).
- No settings dumped as one long form; no tables where a timeline or card reads better.
- No light-mode-first thinking; light mode is a later token swap.

## UX principles (guardrails, not the flow)

- Organize around **work**, not around features: agents, tasks, runs, diffs come first; settings live where they are used (inline, contextual popovers), with only a slim global settings page.
- Surface what needs a human first (permissions, limits, failures), then what is moving, then history.
- Follow Orca's interaction conventions (ORCA_UI_REFERENCE.md) where they fit; also study Claude Code desktop, Codex app, Conductor, Cursor agents for what users reach for.
