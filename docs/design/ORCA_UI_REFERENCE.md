# Orca — UI and interaction reference

Orca ([stablyai/orca](https://github.com/stablyai/orca), MIT) is Director's **UI and interaction inspiration only** (user decision, 2026-12-08). We take its layout model and interaction conventions. We do not copy its visuals, and we do not chase its feature list.
Visual style comes from [UI_STYLE_PROMPT.md](UI_STYLE_PROMPT.md). Where the two disagree, the style brief wins.

Studied: Orca docs (86 pages) and `docs/styleguide/*` at release `v1.4.299`, 2026-12-08. Summaries below are in our own words.

## Layout model to borrow

- **Left sidebar = work, not features.** Orca lists repos and worktrees with live status dots; Director lists projects and their agents/chats (spec §81). Status dot + unread + needs-attention on each row.
- **Center = conversation first.** Orca's native Chat UI: structured tool/agent activity rows, inline visuals, subagent views, queued follow-ups, fork a response, Plan mode, and a hand-off between chat and terminal.
- **Panes on demand.** Terminal, editor, diff, browser open as tabs/splits only when asked; layouts restore after restart.
- **Keyboard spine.** Quick Open (Ctrl/Cmd-P), Jump palette across workspaces (Ctrl/Cmd-J), searchable command surface for every long list.
- **Agents feed / inbox.** One threaded feed of completions, blocked states and new work; ties to notifications. In Director this feeds the status island.
- **Review loop.** Diff viewer → line comments → send all comments to the agent as one batch → re-review. Line-level AI-vs-human attribution.
- **Design Mode.** Click an element in the built-in browser and send its DOM, computed CSS and a screenshot to the agent.

## Component conventions to borrow (shadcn)

- shadcn-style wrappers over Radix; `cmdk` for command surfaces; `sonner` for toasts; `lucide-react` only, default `size-4`, `size-3`/`3.5` for dense rows.
- Use `cn()` for class merging; caller's `className` last; CVA for variants; keep `data-slot` attributes.
- **Button variants by role:** `default` = the one affirmative action · `secondary` = quieter sibling · `outline` = toolbar · `ghost` = icon/row triggers · `link` = inline · `destructive` = data loss only, never Cancel.
- **Pick the right primitive:**

| Need | Use | Not |
|---|---|---|
| Name an icon-only control | Tooltip | HoverCard, `title` |
| Rich hover preview | HoverCard | Tooltip |
| Click menu of actions | DropdownMenu | Popover with hand-made list |
| Right-click actions | ContextMenu | DropdownMenu |
| Click-revealed form/picker | Popover | Dialog |
| Must decide before continuing | Dialog | Popover |
| Edge drawer | Sheet | centred Dialog |
| Pick from known list | Select | custom listbox |
| Pick with search | Command in Popover | Select |
| Transient "Saved/Copied" | toast | Dialog, banner |
| Persistent status ("3 errors") | inline text + Badge | toast |

- **Tooltips** name things; they never teach or warn. Errors and blocking warnings go inline.
- **Shortcut chips** only for shortcuts that really exist, labels matching the platform (⌘ on Mac, Ctrl elsewhere). Never on Cancel/Dismiss.
- **Forms:** label + one-line description in muted small text, shadcn control, trailing metadata under the control.

## Interaction rules to borrow

1. **Feedback matches duration:** under 100 ms nothing · 100 ms–1 s disabled only · 1–3 s disabled + spinner or label swap · 3 s+ named stages ("Cloning…" → "Installing…"). Reserve space so controls don't resize mid-action. Disable at once (no double-submit), but show the loading state after ~200 ms so fast local actions don't flicker and slow remote ones still get feedback.
2. **Siblings read as one design:** components used next to each other share icons, shortcuts and submit behaviour.
3. **Quiet back-out path:** Cancel / Dismiss / Close are ghost, no colour, no shortcut chip. Visual weight goes to the affirmative action.
4. **Chat type scale is fixed:** read-text 13px · labels/timestamps 12px · captions 11px · badges/mono pills 10px · code 12px. No arbitrary sizes; everything scales with one text-size setting.
5. **Reduced motion done right:** remove movement, but give spinners/progress a still state that still says "working".

## Screen review rubric (use for every Director screen)

Top 3 fixes first, then: progressive disclosure (frequent actions visible, rare ones in menus) · one obvious primary action · common flows in 1–2 actions · correct default focus with Enter/Esc · searchable long lists · aligned grid (numbers right-aligned) · concise specific copy, no filler · settings subtext max one line · dialog size matches input · empty states offer the action that fixes them · no cards inside cards · subtle animation only for continuity · assume remote latency.

## Where Director deliberately differs

- Visual style: Director's dark widget style, pixel-glyph agent states, status island (an always-on-top window — Orca has no equivalent).
- Worktrees are hidden implementation detail in Director; Orca puts them in primary navigation.
- Director shows verification state (Planned → Implemented → Tested → Verified) on tasks; Orca shows agent run state.
