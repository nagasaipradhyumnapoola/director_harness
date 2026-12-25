/** What `ssh` asks while the user signs in to a machine (row O-I02). */

export type SshAsk = {
  id: number;
  host: string;
  question: "trust" | "confirm" | "notice" | "password" | "once";
  /** As `ssh` or the machine put it. */
  prompt: string;
  /** The answer before was wrong. */
  again: boolean;
};

const heard = new Set<() => void>();
/** Tells when a question came or is settled. */
export function onSsh(f: () => void): () => void {
  heard.add(f);
  return () => void heard.delete(f);
}
export function sshChanged() {
  for (const f of heard) f();
}

/** Whether signing in may help against why a machine was not reached. */
export function wantsSignIn(why: string): boolean {
  return why.includes("director host sign-in ");
}

export function sshTitle(a: SshAsk): string {
  if (a.question === "trust") return `Is this ${a.host}?`;
  if (a.question === "notice") return `${a.host} waits for your key`;
  return `Sign in to ${a.host}`;
}

/** The fingerprint in a question about a host key. */
export function fingerprint(prompt: string): string | null {
  return /\b(?:SHA256:[A-Za-z0-9+/=]+|MD5(?::[0-9a-f]{2}){16})/.exec(prompt)?.[0] ?? null;
}
