import { useEffect, useState } from "react";

const STEADY = 700;

/** Whether a question has been there long enough to be answered: a click that
 *  was meant for what was there before does not count. */
export function useSteady(id: string | number | undefined): boolean {
  const [seen, setSeen] = useState<string | number | undefined>();
  useEffect(() => {
    if (id === undefined) return;
    const t = setTimeout(() => setSeen(id), STEADY);
    return () => clearTimeout(t);
  }, [id]);
  return id !== undefined && seen === id;
}
