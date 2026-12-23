import { Lock } from "lucide-react";
import { useEffect, useState } from "react";
import type { Client, Managed } from "@/lib/api";
import { limits, type Part } from "@/lib/managed";

/** The administrator's policy, once it is known. */
export function useManaged(client: Client): Managed | null {
  const [m, setM] = useState<Managed | null>(null);
  useEffect(() => {
    let gone = false;
    client.managed().then(
      (x) => !gone && setM(x),
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [client]);
  return m;
}

/** Says what the administrator of this computer turned off here, before
 *  somebody tries it. Nothing where nothing is. */
export function ManagedNote({ client, part }: { client: Client; part: Part }) {
  const m = useManaged(client);
  const said = m ? limits(m, part) : null;
  if (!said) return null;
  return (
    <div role="note" className="flex items-start gap-2.5 border-b border-line px-5 py-2.5 text-[12px] text-text-2">
      <Lock className="mt-px size-3.5 shrink-0 text-warning" />
      <span>{said}</span>
    </div>
  );
}
