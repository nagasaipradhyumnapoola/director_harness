import { Table2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import {
  addColumn,
  addRow,
  copyCells,
  pasteCells,
  readTable,
  removeColumns,
  removeRows,
  setCells,
  widths,
} from "@/lib/table";
import { cn } from "@/lib/utils";
import { type LookProps, useText } from "@/views/text-look";

const ROW = 28;
/** Rows and columns drawn beyond what is seen. */
const SPARE = 8;
type At = { row: number; col: number };

/** A CSV or TSV file as a table to change (row O-D04). The first row stays in
 *  sight, for it mostly names the columns. */
export default function LookTable(p: LookProps) {
  const text = useText(p);
  const t = useMemo(() => readTable(text, p.name), [text, p.name]);
  // Not with every letter: a column would grow while one types into it.
  const [cols, setCols] = useState(() => widths(t, 7.2, 72, 360));
  if (cols.length !== t.width) setCols(widths(t, 7.2, 72, 360));
  const lefts = useMemo(() => {
    const out = [0];
    for (const w of cols) out.push(out.at(-1)! + w);
    return out;
  }, [cols]);
  const side = Math.max(40, String(t.rows.length).length * 8 + 20);

  const box = useRef<HTMLDivElement>(null);
  /** Has the focus all the time, over the cell one is at: whatever writes
   *  text, an input method or dictation too, starts to change that cell. */
  const field = useRef<HTMLTextAreaElement>(null);
  const focus = () => field.current?.focus({ preventScroll: true });
  const [seen, setSeen] = useState({ top: 0, left: 0, w: 800, h: 600 });
  const [cur, setCur] = useState<At>({ row: 0, col: 0 });
  const [other, setOther] = useState<At>({ row: 0, col: 0 });
  const [edit, setEdit] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const drag = useRef(false);

  const look = () => {
    const b = box.current;
    if (b) setSeen({ top: b.scrollTop, left: b.scrollLeft, w: b.clientWidth, h: b.clientHeight });
  };
  useEffect(() => {
    if (!box.current) return;
    const o = new ResizeObserver(look);
    o.observe(box.current);
    focus();
    return () => o.disconnect();
  }, []);
  useEffect(() => {
    const up = () => void (drag.current = false);
    window.addEventListener("pointerup", up);
    return () => window.removeEventListener("pointerup", up);
  }, []);

  const rows = t.rows.length;
  const clamp = (a: At): At => ({
    row: Math.max(0, Math.min(rows - 1, a.row)),
    col: Math.max(0, Math.min(t.width - 1, a.col)),
  });
  // Something else may have taken rows away.
  const at = clamp(cur);
  const to = clamp(other);
  const r0 = Math.min(at.row, to.row);
  const r1 = Math.max(at.row, to.row);
  const c0 = Math.min(at.col, to.col);
  const c1 = Math.max(at.col, to.col);

  const go = (a: At, stretch = false) => {
    const n = clamp(a);
    if (stretch) setOther(n);
    else {
      setCur(n);
      setOther(n);
    }
    const b = box.current;
    if (!b) return;
    // The first row and the numbers cover what is under them.
    const y = n.row * ROW;
    if (n.row > 0 && y < b.scrollTop + ROW) b.scrollTop = y - ROW;
    else if (y + ROW > b.scrollTop + b.clientHeight) b.scrollTop = y + ROW - b.clientHeight;
    const x = lefts[n.col]!;
    const w = Math.min(cols[n.col]!, b.clientWidth - side);
    if (x < b.scrollLeft) b.scrollLeft = x;
    else if (side + x + w > b.scrollLeft + b.clientWidth) b.scrollLeft = side + x + w - b.clientWidth;
  };
  const put = (now: string) => p.buffer.replace(now);
  const commit = (move?: [number, number]) => {
    if (edit !== null) put(setCells(t, [{ ...at, value: edit }]));
    setEdit(null);
    if (!move) return;
    const next = { row: at.row + move[0], col: at.col + move[1] };
    // Going on below the last row starts a new one.
    if (edit !== null && next.row >= rows) {
      put(addRow(readTable(p.buffer.text(), p.name), rows));
      setCur(next);
      setOther(next);
    } else go(next);
  };
  const clear = () => {
    const all = [];
    for (let row = r0; row <= r1; row++) for (let col = c0; col <= c1; col++) all.push({ row, col, value: "" });
    put(setCells(t, all));
  };

  const write = (e: React.KeyboardEvent<HTMLTextAreaElement>, now: string) => {
    if (e.key === "Escape") setEdit(null);
    else if (e.key === "Tab") commit([0, e.shiftKey ? -1 : 1]);
    else if (e.key === "Enter" && !e.altKey) commit([e.shiftKey ? -1 : 1, 0]);
    else if (e.key === "Enter") {
      const { selectionStart: a, selectionEnd: z } = e.currentTarget;
      setEdit(`${now.slice(0, a)}\n${now.slice(z)}`);
    } else return;
    e.preventDefault();
  };
  const keys = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    // The key belongs to the input method for as long as it is choosing.
    if (e.nativeEvent.isComposing) return;
    if (edit !== null) return write(e, edit);
    const ctrl = e.ctrlKey || e.metaKey;
    const low = e.key.toLowerCase();
    const from = e.shiftKey ? to : at;
    const page = Math.max(1, Math.floor(seen.h / ROW) - 2);
    const moves: Record<string, At> = {
      ArrowUp: { row: ctrl ? 0 : from.row - 1, col: from.col },
      ArrowDown: { row: ctrl ? rows : from.row + 1, col: from.col },
      ArrowLeft: { row: from.row, col: ctrl ? 0 : from.col - 1 },
      ArrowRight: { row: from.row, col: ctrl ? t.width : from.col + 1 },
      PageUp: { row: from.row - page, col: from.col },
      PageDown: { row: from.row + page, col: from.col },
      Home: { row: ctrl ? 0 : from.row, col: 0 },
      End: { row: ctrl ? rows : from.row, col: t.width },
    };
    const m = moves[e.key];
    if (m) go(m, e.shiftKey);
    else if (ctrl && low === "a") {
      setCur({ row: 0, col: 0 });
      setOther({ row: rows - 1, col: t.width - 1 });
    } else if (ctrl && (low === "z" || low === "y")) p.onUndo(low === "y" || e.shiftKey);
    else if (ctrl || e.altKey) return;
    else if (e.key === "Enter" || e.key === "F2") setEdit(t.rows[at.row]?.[at.col]?.value ?? "");
    else if (e.key === "Tab") {
      // At the edges Tab leaves the table, as everywhere else.
      const next = at.col + (e.shiftKey ? -1 : 1);
      if (next < 0 || next >= t.width) return;
      go({ row: at.row, col: next });
    } else if (e.key === "Delete" || e.key === "Backspace") clear();
    else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) openMenu();
    else if (e.key === "Escape") setOther(at);
    else return;
    e.preventDefault();
  };
  const openMenu = () => {
    const b = box.current!.getBoundingClientRect();
    setMenu({
      x: b.left + side + lefts[at.col]! - seen.left + 12,
      y: b.top + (at.row ? at.row * ROW - seen.top : 0) + ROW,
    });
  };

  const first = Math.max(1, Math.floor(seen.top / ROW) - SPARE);
  const last = Math.min(rows - 1, Math.ceil((seen.top + seen.h) / ROW) + SPARE);
  let colFrom = 0;
  while (colFrom < t.width - 1 && lefts[colFrom + 1]! < seen.left - 200) colFrom++;
  let colTo = colFrom;
  while (colTo < t.width - 1 && lefts[colTo + 1]! < seen.left + seen.w + 200) colTo++;

  const line = (row: number) => (
    <div
      key={row}
      role="row"
      aria-rowindex={row + 1}
      className={cn("flex", row ? "absolute left-0" : "sticky top-0 z-20 bg-surface-2 font-medium")}
      style={{ top: row ? row * ROW : 0, height: ROW, width: side + lefts.at(-1)! }}
    >
      <div
        role="rowheader"
        className="sticky left-0 z-10 shrink-0 select-none border-b border-r border-line bg-surface-1 pr-2 pt-[6px] text-right font-mono text-[11px] font-normal text-text-3"
        style={{ width: side }}
        onPointerDown={(e) => {
          if (edit !== null) commit();
          e.preventDefault();
          setCur({ row, col: 0 });
          setOther({ row, col: t.width - 1 });
        }}
      >
        {row + 1}
      </div>
      <div className="shrink-0" style={{ width: lefts[colFrom] }} />
      {Array.from({ length: colTo - colFrom + 1 }, (_, i) => {
        const col = colFrom + i;
        const cell = t.rows[row]![col];
        const here = row === at.row && col === at.col;
        const chosen = row >= r0 && row <= r1 && col >= c0 && col <= c1;
        return (
          <div
            key={col}
            role={row ? "gridcell" : "columnheader"}
            aria-colindex={col + 1}
            aria-selected={chosen}
            title={cell && cell.value.length * 7.2 > cols[col]! - 20 ? cell.value : undefined}
            style={{ width: cols[col] }}
            className={cn(
              "relative shrink-0 truncate whitespace-pre border-b border-r border-line px-2.5 pt-[5px] text-[12px] text-text-1",
              !cell && "bg-surface-1/60",
              chosen && !here && "bg-info/15",
              here && "outline outline-2 -outline-offset-2 outline-info",
            )}
            onPointerDown={(e) => {
              if (edit !== null) commit();
              if (e.button === 2 && chosen) return;
              drag.current = e.button === 0;
              go({ row, col }, e.shiftKey);
            }}
            onPointerEnter={() => drag.current && setOther({ row, col })}
            onDoubleClick={() => edit === null && setEdit(cell?.value ?? "")}
            onContextMenu={(e) => {
              e.preventDefault();
              setMenu({ x: e.clientX, y: e.clientY });
            }}
          >
            {/* Lines inside a cell are shown as one, with a mark between them. */}
            {cell?.value.replace(/\r\n|\r|\n/g, " ⏎ ")}
          </div>
        );
      })}
    </div>
  );

  const act = (now: string, then?: At) => {
    put(now);
    if (then) {
      setCur(then);
      setOther(then);
    }
  };
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div
        ref={box}
        role="grid"
        aria-label={p.name}
        aria-rowcount={rows}
        aria-colcount={t.width}
        aria-multiselectable
        onScroll={look}
        onCopy={(e) => {
          if (edit !== null) return;
          e.preventDefault();
          e.clipboardData.setData("text/plain", copyCells(t, r0, r1, c0, c1));
        }}
        onCut={(e) => {
          if (edit !== null) return;
          e.preventDefault();
          e.clipboardData.setData("text/plain", copyCells(t, r0, r1, c0, c1));
          clear();
        }}
        onPaste={(e) => {
          if (edit !== null) return;
          e.preventDefault();
          const clip = e.clipboardData.getData("text/plain");
          if (clip) put(pasteCells(t, r0, c0, clip));
        }}
        className="min-h-0 flex-1 overflow-auto outline-none"
      >
        <div
          className="relative"
          style={{ height: rows * ROW, width: side + lefts.at(-1)! }}
          onMouseDown={(e) => {
            if (e.target === field.current) return;
            e.preventDefault();
            focus();
          }}
        >
          <div
            className={cn("w-0", at.row ? "absolute z-10" : "sticky z-30 h-0")}
            style={{ top: at.row * ROW, left: at.row ? side + lefts[at.col]! : undefined, marginLeft: at.row ? undefined : side + lefts[at.col]! }}
          >
            <textarea
              ref={field}
              aria-label={`Row ${at.row + 1}, ${(at.row && t.rows[0]![at.col]?.value) || `column ${at.col + 1}`}`}
              value={edit ?? ""}
              onChange={(e) => {
                if (edit === null) go(at);
                setEdit(e.target.value);
              }}
              onBlur={() => edit !== null && commit()}
              onKeyDown={keys}
              style={{
                width: cols[at.col],
                height: 10 + 18 * Math.min(6, edit?.split("\n").length ?? 1),
              }}
              className={cn(
                "block resize-none whitespace-pre bg-surface-2 px-2.5 pt-[5px] text-[12px] leading-[18px] text-text-1 outline outline-2 -outline-offset-2 outline-info",
                edit === null && "pointer-events-none opacity-0",
              )}
            />
          </div>
          {line(0)}
          {Array.from({ length: Math.max(0, last - first + 1) }, (_, i) => line(first + i))}
        </div>
      </div>
      {/* The field stays the same one, so what is under it has to be said. */}
      <span className="sr-only" aria-live="polite">
        {edit === null && `Row ${at.row + 1}, column ${at.col + 1}: ${t.rows[at.row]?.[at.col]?.value || "empty"}`}
      </span>
      <div className="flex h-9 shrink-0 items-center gap-2 border-t border-line pl-3 pr-1.5 text-[11px] text-text-3">
        <span className="flex-1">
          {rows === 1 ? "1 row" : `${rows} rows`}, {t.width === 1 ? "1 column" : `${t.width} columns`}
        </span>
        <Button variant="ghost" size="sm" aria-haspopup="menu" onClick={openMenu}>
          <Table2 /> Rows and columns
        </Button>
      </div>
      <DropdownMenu
        open={!!menu}
        onOpenChange={(o) => {
          if (!o) setMenu(null);
        }}
      >
        <DropdownMenuTrigger asChild>
          <span aria-hidden className="fixed size-0" style={{ left: menu?.x ?? 0, top: menu?.y ?? 0 }} />
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="start"
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            focus();
          }}
        >
          <DropdownMenuItem onSelect={() => act(addRow(t, r0), { row: r0, col: at.col })}>Row above</DropdownMenuItem>
          <DropdownMenuItem onSelect={() => act(addRow(t, r1 + 1), { row: r1 + 1, col: at.col })}>Row below</DropdownMenuItem>
          <DropdownMenuItem onSelect={() => act(addColumn(t, c0), { row: at.row, col: c0 })}>
            Column to the left
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => act(addColumn(t, c1 + 1), { row: at.row, col: c1 + 1 })}>
            Column to the right
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem danger onSelect={() => act(removeRows(t, r0, r1), { row: r0, col: at.col })}>
            {r1 === r0 ? "Delete row" : `Delete ${r1 - r0 + 1} rows`}
          </DropdownMenuItem>
          <DropdownMenuItem danger onSelect={() => act(removeColumns(t, c0, c1), { row: at.row, col: c0 })}>
            {c1 === c0 ? "Delete column" : `Delete ${c1 - c0 + 1} columns`}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}
