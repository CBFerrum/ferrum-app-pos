// A serial scale (design S14 B2.1, B3.4): the register device says what to send to ask for a weight (hex; empty: the scale
// sends on its own) and how to read what comes back (a regular expression with a group named `weight`, and optionally
// one named `stable` that must match for the reading to count). Only a stable reading is taken; none within three
// seconds and the cashier types the weight (the line says so).

import type { Doc } from "@ferrum/records";
import { serialPort } from "./link";

export interface Reading {
  weight: string;
  unit: string;
}

/** The last stable reading in `text`, or null. Without a `stable` group, any reading counts. */
export function parseWeight(text: string, pattern: string): string | null {
  let re: RegExp;
  try {
    re = new RegExp(pattern, "g");
  } catch {
    return null;
  }
  let last: string | null = null;
  for (const m of text.matchAll(re)) {
    const g = m.groups ?? {};
    if (g.weight === undefined) continue;
    if ("stable" in g && !g.stable) continue;
    const w = g.weight.trim().replace(",", ".");
    if (/^-?\d+(\.\d+)?$/.test(w) && Number(w) > 0) last = w.replace(/^(-?)0+(?=\d)/, "$1");
  }
  return last;
}

const fromHex = (hex: string) => new Uint8Array((hex.replace(/[^0-9a-f]/gi, "").match(/../g) ?? []).map((b) => parseInt(b, 16)));

export class Unsettled extends Error {}

/** One stable weight from the paired scale, within `ms`. */
export async function readScale(device: Doc, ms = 3000): Promise<Reading> {
  const port = await serialPort(String(device.id));
  if (!port) throw new Unsettled("not paired");
  await port.open({ baudRate: Number(device.baud) || 9600 });
  const reader = port.readable!.getReader();
  const stop = setTimeout(() => void reader.cancel().catch(() => {}), ms);
  try {
    const ask = String(device.scale_request ?? "");
    if (ask) {
      const w = port.writable!.getWriter();
      await w.write(fromHex(ask));
      w.releaseLock();
    }
    const decoder = new TextDecoder();
    let text = "";
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      text = (text + decoder.decode(value, { stream: true })).slice(-512);
      const weight = parseWeight(text, String(device.scale_pattern ?? ""));
      if (weight) return { weight, unit: String(device.scale_unit || "kg") };
    }
    throw new Unsettled("the scale did not settle");
  } finally {
    clearTimeout(stop);
    reader.releaseLock();
    await port.close().catch(() => {});
  }
}
