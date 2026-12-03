// What the receipt dialog and the devices dialog load when a printer is used (not in the till's first script).

import type { Doc } from "@ferrum/records";
import { canvasRaster, encode, kickOnly, loadEncoder, parseLines, type Line } from "./escpos";
import { paired, reachable, send, type Outcome, type Route } from "./link";
import { answer as answerWith, printOriginal, type Printed } from "./receipt";
import { paperLines, printReceipt, sendToGateway, settleReceipt } from "../lib/server";

const num = (v: unknown) => Number(v) || 0;

/** The register's receipt printer this computer reaches and has paired, if any. */
export function printerOf(devices: Doc[]): Doc | null {
  return (
    devices.find((d) => d.kind === "Receipt Printer" && d.route !== "Second Screen" && reachable(String(d.route)) && (d.route === "Gateway" || paired(String(d.id)))) ?? null
  );
}

async function bytesOf(device: Doc, lines: Line[], kick: string | null): Promise<Uint8Array> {
  const make = await loadEncoder();
  return encode(lines, { columns: num(device.columns) || 48, kick, codePage: (device.code_page as string) || null }, make, canvasRaster);
}

const write = (device: Doc, bytes: Uint8Array) => send(String(device.id), device.route as Route, num(device.baud), bytes);

const hexOf = (bytes: Uint8Array) => Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");

/** The sale's original to `device`: written from this browser, or handed to the gateway's ledger as one command. */
export const toPrinter = (session: string, sale: string, device: Doc): Promise<Printed> => {
  let event = "";
  return printOriginal(device, {
    issue: async (d) => {
      const issued = await printReceipt(session, sale, d);
      event = issued.event;
      return issued;
    },
    lines: paperLines,
    encode: (text, kick) => bytesOf(device, parseLines(text), kick),
    send: (bytes) =>
      device.route === "Gateway"
        ? sendToGateway(event, hexOf(bytes)).then(
            (): Outcome => "sent",
            // Refused: nothing was issued. Not answered, or sent before (409): the ledger holds it, and says itself.
            (e: { status?: number }): Outcome => (e.status && e.status >= 400 && e.status < 500 && e.status !== 409 ? "not_sent" : "sent"),
          )
        : write(device, bytes),
    settle: settleReceipt,
  });
};

export const answer = (event: string, printed: boolean) => answerWith(event, printed, settleReceipt);

/** A test page, from nothing the register keeps: no sale, no drawer. */
export const testPrint = (device: Doc, words: string[]): Promise<Outcome> =>
  bytesOf(device, [...words.map((text, i) => ({ kind: "text" as const, text, center: i === 0, bold: i === 0 })), { kind: "cut" }], null).then((b) => write(device, b));

/** The drawer's kick alone, after the register recorded the No Sale. */
export const kick = async (device: Doc): Promise<Outcome> => write(device, kickOnly(String(device.cash_drawer), await loadEncoder()));
