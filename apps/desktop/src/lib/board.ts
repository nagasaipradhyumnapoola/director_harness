/** A card of a board, whatever it stands for. */
export interface Card {
  id: string;
  title: string;
  column: string;
  /** Said beside its title, such as a key and who has it. */
  about?: string;
}

/** The columns with their cards. A state the board has no column for gets
 *  one in front, so that no card is lost. */
export function laid<T extends Card>(columns: string[], cards: T[]): { name: string; cards: T[] }[] {
  const strange = [...new Set(cards.map((c) => c.column))].filter((c) => !columns.includes(c));
  return [...strange, ...columns].map((name) => ({ name, cards: cards.filter((c) => c.column === name) }));
}

/** The column beside, for the keyboard. */
export function beside(columns: string[], now: string, step: -1 | 1): string | null {
  const at = columns.indexOf(now);
  return at < 0 ? null : (columns[at + step] ?? null);
}
