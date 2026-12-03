// The sale's original receipt to one of the register's printers (design S14 B2.4, "till (browser route)"): the register
// issues it once, the till encodes the register's lines and writes them, and says what came out. A receipt that never
// left gives the sale its original back (the next press prints it); one whose write broke off is Unknown until a person
// says whether it printed. The drawer opens only when the register said so for this receipt.

import type { Doc } from "@ferrum/records";
import type { Outcome } from "./link";
import type { ReceiptEvent, Settled } from "../lib/server";

export interface PrintCalls {
  issue: (device: string) => Promise<ReceiptEvent>;
  lines: (event: string) => Promise<string>;
  /** The bytes of the lines, with the drawer's kick when `kick` names a pin. */
  encode: (text: string, kick: string | null) => Promise<Uint8Array>;
  send: (bytes: Uint8Array) => Promise<Outcome>;
  settle: (event: string, outcome: Settled) => Promise<unknown>;
}

/** How a press ended: printed; not sent (the original is the sale's again); unknown (ask the person, then `answer`). */
export type Printed = { outcome: Outcome; event: string };

export async function printOriginal(device: Doc, calls: PrintCalls): Promise<Printed> {
  const issued = await calls.issue(String(device.id));
  // A fiscal device printed it, or the register printed it at once: nothing to write.
  if (issued.state === "Printed") return { outcome: "printed", event: issued.event };
  let outcome: Outcome;
  try {
    const text = await calls.lines(issued.event);
    const bytes = await calls.encode(text, issued.drawer ? String(device.cash_drawer ?? "") || null : null);
    outcome = await calls.send(bytes);
  } catch {
    // Nothing was written: the lines or the encoder failed before the printer was reached.
    outcome = "not_sent";
  }
  // Said once; if this is lost the original stays Issued and the register's Receipts in doubt has it. A gateway's ledger
  // says itself what came out.
  if (outcome !== "sent") await calls.settle(issued.event, outcome).catch(() => {});
  return { outcome, event: issued.event };
}

/** The person's answer for a receipt whose write broke off. */
export const answer = (event: string, printed: boolean, settle: PrintCalls["settle"]) => settle(event, printed ? "printed" : "not_printed");
