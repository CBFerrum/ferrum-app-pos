// The app shell's own scanner (S13-A5): where the shell can scan (the native app), the till's camera button asks it; else,
// or when it fails, the till's own camera dialog (S14-12). Read through an optional type: before the shell has a device
// API, `shellScan` is null and the button behaves as before.

import { shell } from "@ferrum/client";

export type Scan = (o?: { formats?: string[] }) => Promise<{ text: string; format: string } | { cancelled: true }>;

export function shellScan(): Scan | null {
  const sh = shell() as unknown as { supports?: (f: string) => boolean; device?: { scan?: Scan } };
  return sh.supports?.("device.scan") && sh.device?.scan ? (o) => sh.device!.scan!(o) : null;
}

/** The camera button: the shell's scanner when there is one (a code goes in as typed entry does; cancelled, nothing), else
 *  or on its failure the till's camera dialog. */
export async function cameraPress(scan: Scan | null, openDialog: () => void, scanText: (text: string) => void): Promise<void> {
  if (!scan) return openDialog();
  try {
    const r = await scan();
    if ("text" in r && r.text) scanText(r.text);
  } catch {
    openDialog();
  }
}
