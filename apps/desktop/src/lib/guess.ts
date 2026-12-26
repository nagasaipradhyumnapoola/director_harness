/** What is typed on a machine far away, shown before that machine answers.
 *
 *  Only what is sure to appear is shown: one letter after the other at the
 *  end of a line, once the line is known to show what is typed. A password
 *  is never shown, because nothing of it comes back; a program that hides
 *  the cursor or draws the whole screen puts letters where it likes. */

export type At = { x: number; y: number };
/** What a guess needs to know of the screen. Lines count from the first one
 *  that is kept, not from the top of what is shown. */
export type View = {
  cols: number;
  cursor: At;
  hidden: boolean;
  full: boolean;
  /** The character of a cell, empty for none. */
  cell: (at: At) => string;
};
export type Guessed = At & { char: string };

/** From how long an answer takes, in milliseconds, it is worth it. */
const SLOW = 80;
/** After how long nothing comes back any more. */
const PATIENCE = 3000;
/** One character that takes one cell. */
const ONE = /^[\x20-\x7e\u00a1-\u00ac\u00ae-\u024f]$/;

export class Guess {
  private pending: (Guessed & { since: number })[] = [];
  /** This line shows what is typed. */
  private sure = false;
  private lag = 0;
  /** Until when something is on its way of which nobody knows where it ends
   *  up. */
  private blind = 0;

  private lose(now: number) {
    this.pending = [];
    this.sure = false;
    this.blind = now + Math.max(500, this.lag * 3);
  }

  typed(text: string, view: View, now: number) {
    if (view.hidden || view.full || !ONE.test(text)) return this.lose(now);
    if (now < this.blind) {
      this.blind = Math.max(this.blind, now + this.lag * 2);
      return;
    }
    const last = this.pending.at(-1);
    const at = last ? { x: last.x + 1, y: last.y } : view.cursor;
    if (at.x >= view.cols - 1) return this.lose(now);
    // In the middle of a line the rest of it moves too.
    for (let x = at.x; x < view.cols; x++) if (view.cell({ x, y: at.y }).trim()) return this.lose(now);
    this.pending.push({ x: at.x, y: at.y, char: text, since: now });
  }

  /** Something was drawn: what was right is there now. */
  drawn(view: View, now: number) {
    if (view.hidden || view.full) {
      if (this.pending.length) this.lose(now);
      return;
    }
    for (;;) {
      const p = this.pending[0];
      if (!p) return;
      const past = view.cursor.y > p.y || (view.cursor.y === p.y && view.cursor.x > p.x);
      // A space looks the same before and after.
      if (past && (view.cell(p) || " ") === p.char) {
        const took = now - p.since;
        this.lag = this.lag ? this.lag * 0.7 + took * 0.3 : took;
        this.sure = true;
        this.pending.shift();
        continue;
      }
      const waits = view.cursor.y === p.y && view.cursor.x === p.x && !view.cell(p).trim();
      if (!waits || now - p.since > PATIENCE) this.lose(now);
      return;
    }
  }

  /** The screen begins anew. */
  clear() {
    this.pending = [];
    this.sure = false;
    this.blind = 0;
  }

  /** What to show now. */
  shown(when: "never" | "slow" | "always", now: number): Guessed[] {
    if (when === "never" || !this.sure || (when === "slow" && this.lag < SLOW)) return [];
    if (this.pending[0] && now - this.pending[0].since > PATIENCE) return [];
    return this.pending;
  }
}
