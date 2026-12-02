// What the receipt dialog and the devices dialog load when a printer is used (not in the till's first script).

import type { Doc } from "@ferrum/records";
import { canvasRaster, encode, kickOnly, loadEncoder, parseLines, type Line } from "./escpos";
import { paired, reachable, send, type Outcome, type Route } from "./link";
import { answer as answerWith, printOriginal, type Printed } from "./receipt";
import { paperLines, printReceipt, settleReceipt } from "../lib/server";

const num = (v: unknown) => Number(v) || 0;

/** The register's receipt printer this computer reaches and has paired, if any. */
export function printerOf(devices: Doc[]): Doc | null {
  return devices.find((d) => d.kind === "Receipt Printer" && reachable(String(d.route)) && paired(String(d.id)) && d.route !== "Second Screen") ?? null;
}

async function bytesOf(device: Doc, lines: Line[], kick: string | null): Promise<Uint8Array> {
  const make = await loadEncoder();
  return encode(lines, { columns: num(device.columns) || 48, kick, codePage: (device.code_page as string) || null }, make, canvasRaster);
}

const write = (device: Doc, bytes: Uint8Array) => send(String(device.id), device.route as Route, num(device.baud), bytes);

/** The sale's original to `device`; `attempt` counts the originals given back in this dialog. */
export const toPrinter = (session: string, sale: string, device: Doc, attempt: number): Promise<Printed> =>
  printOriginal(device, {
    issue: (d) => printReceipt(session, sale, d, attempt),
    lines: paperLines,
    encode: (text, kick) => bytesOf(device, parseLines(text), kick),
    send: (bytes) => write(device, bytes),
    settle: settleReceipt,
  });

export const answer = (event: string, printed: boolean) => answerWith(event, printed, settleReceipt);

/** A test page, from nothing the register keeps: no sale, no drawer. */
export const testPrint = (device: Doc, words: string[]): Promise<Outcome> =>
  bytesOf(device, [...words.map((text, i) => ({ kind: "text" as const, text, center: i === 0, bold: i === 0 })), { kind: "cut" }], null).then((b) => write(device, b));

/** The drawer's kick alone, after the register recorded the No Sale. */
export const kick = async (device: Doc): Promise<Outcome> => write(device, kickOnly(String(device.cash_drawer), await loadEncoder()));
