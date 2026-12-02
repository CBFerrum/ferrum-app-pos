// The customer display on a second screen (design S14 B7): a window on the same computer that follows the till through a
// BroadcastChannel (every browser has one). The till says what the customer may see: the lines, the total, the change,
// thank you. Never the customer's details beyond their name.

export interface Shown {
  lines: { name: string; qty: number; amount: string }[];
  total: string;
  /** The sale is paid: the change handed back, and thank you. */
  done?: { change: string } | null;
  customer?: string | null;
}

export const EMPTY: Shown = { lines: [], total: "", done: null, customer: null };

const name = (profile: string) => `ferrum.pos.display.${profile}`;

/** Tells the register's display what to show. Nothing when the browser has no channel. */
export function show(profile: string, what: Shown): void {
  if (typeof BroadcastChannel === "undefined") return;
  const c = new BroadcastChannel(name(profile));
  c.postMessage(what);
  c.close();
}

/** Follows what the register's till shows; answers how to stop. */
export function follow(profile: string, on: (what: Shown) => void): () => void {
  if (typeof BroadcastChannel === "undefined") return () => {};
  const c = new BroadcastChannel(name(profile));
  c.onmessage = (e: MessageEvent<Shown>) => on({ ...EMPTY, ...e.data });
  return () => c.close();
}
