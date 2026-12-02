// The receipt printer's bytes, made in the till from the lines the register renders (`GET /paper/{event}?format=text`):
// a line `[[c]]…` is centred, `[[b]]…` bold (both may lead a line), `[[qr:<data>]]` is a QR code, `[[cut]]` cuts. The
// encoder (vendored, `../vendor/receipt-printer`) picks a code page per line; a line in a script no code page holds
// (Devanagari, Arabic: the till ships `hi` and `ar`) is drawn and sent as an image. Loaded only when a printer prints.

export type Line = { kind: "text"; text: string; center: boolean; bold: boolean } | { kind: "qr"; data: string } | { kind: "cut" };

/** The register's lines, markers read. */
export function parseLines(text: string): Line[] {
  const out: Line[] = [];
  for (const raw of text.replace(/\r\n?/g, "\n").split("\n")) {
    if (raw.trim() === "[[cut]]") {
      out.push({ kind: "cut" });
      continue;
    }
    const qr = /^\s*\[\[qr:(.*)\]\]\s*$/.exec(raw);
    if (qr) {
      if (qr[1]) out.push({ kind: "qr", data: qr[1] });
      continue;
    }
    let rest = raw;
    let center = false;
    let bold = false;
    for (;;) {
      if (rest.startsWith("[[c]]")) (center = true), (rest = rest.slice(5));
      else if (rest.startsWith("[[b]]")) (bold = true), (rest = rest.slice(5));
      else break;
    }
    out.push({ kind: "text", text: rest, center, bold });
  }
  // The template's last line break leaves an empty line after the cut: nothing to print.
  while (out.length && out[out.length - 1].kind === "text" && !(out[out.length - 1] as { text: string }).text) out.pop();
  return out;
}

/** Whether a line needs drawing: it holds a letter beyond Latin, Greek and Cyrillic (which printers' code pages hold);
 *  punctuation and currency signs are the encoder's to place. */
export function needsRaster(text: string): boolean {
  for (const ch of text) {
    const c = ch.codePointAt(0)!;
    if (c > 0x4ff && !(c >= 0x2000 && c <= 0x20cf)) return true;
  }
  return false;
}

/** The two drawer pins a printer's kick pulses (ESC p m). */
export const DRAWER_PIN: Record<string, number | undefined> = { "Pin 2": 0, "Pin 5": 1 };

/** A line drawn for the printer: `width` dots wide, a multiple of 24 high. */
export type Raster = (text: string, opts: { width: number; center: boolean; bold: boolean }) => { image: unknown; width: number; height: number };

export interface EncoderLike {
  initialize(): EncoderLike;
  align(a: "left" | "center" | "right"): EncoderLike;
  bold(on?: boolean): EncoderLike;
  line(text: string): EncoderLike;
  qrcode(data: string): EncoderLike;
  image(input: unknown, width: number, height: number, algorithm?: "threshold"): EncoderLike;
  pulse(device?: number): EncoderLike;
  cut(): EncoderLike;
  encode(): Uint8Array;
}

export interface Encode {
  columns: number;
  /** "Pin 2" or "Pin 5" to open the drawer with this receipt; nothing otherwise. */
  kick?: string | null;
  codePage?: string | null;
}

/** The bytes of a receipt: its lines, then the drawer's kick when asked, then a cut (one only, even when the lines end in
 *  one). `make` gives the encoder (the vendored one, or a stand-in in tests); `raster` draws a line no code page holds. */
export function encode(lines: Line[], opts: Encode, make: (o: { columns: number; codePage?: string }) => EncoderLike, raster: Raster): Uint8Array {
  const e = make({ columns: opts.columns, ...(opts.codePage ? { codePage: opts.codePage } : {}) }).initialize();
  const width = Math.floor((opts.columns * 12) / 8) * 8;
  for (const l of lines) {
    if (l.kind === "cut") continue;
    if (l.kind === "qr") {
      e.align("center").qrcode(l.data).align("left");
      continue;
    }
    if (needsRaster(l.text)) {
      const r = raster(l.text, { width, center: l.center, bold: l.bold });
      e.image(r.image, r.width, r.height, "threshold");
      continue;
    }
    e.align(l.center ? "center" : "left").bold(l.bold).line(l.text).bold(false).align("left");
  }
  const pin = opts.kick ? DRAWER_PIN[opts.kick] : undefined;
  if (pin !== undefined) e.pulse(pin);
  return e.cut().encode();
}

/** Only the drawer's kick (a No Sale): no paper. */
export function kickOnly(pin: string, make: (o: { columns: number }) => EncoderLike): Uint8Array {
  const n = DRAWER_PIN[pin];
  if (n === undefined) return new Uint8Array();
  return make({ columns: 48 }).initialize().pulse(n).encode();
}

/** The vendored encoder, loaded when first needed (it is not in the till's first script). */
export async function loadEncoder(): Promise<(o: { columns: number; codePage?: string }) => EncoderLike> {
  // The encoder's image support names the browser's ImageData when it loads; a page always has one.
  const { default: Encoder } = await import("../vendor/receipt-printer/receipt-printer-encoder.js");
  return ({ columns, codePage }) =>
    new Encoder({ language: "esc-pos", columns, ...(codePage ? { codepageCandidates: [codePage] } : {}) }) as unknown as EncoderLike;
}

/** A line drawn on a canvas (in a page): the system's fonts hold every script the till's languages need. */
export const canvasRaster: Raster = (text, { width, center, bold }) => {
  const height = 24;
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const g = canvas.getContext("2d")!;
  g.fillStyle = "#fff"; // ui-lint-allow raw-color: paper, not interface: the printer prints black dots on white
  g.fillRect(0, 0, width, height);
  g.fillStyle = "#000"; // ui-lint-allow raw-color: paper, not interface: the printer prints black dots on white
  g.font = `${bold ? "bold " : ""}20px system-ui, sans-serif`;
  g.textBaseline = "middle";
  g.direction = /[֐-ࣿ]/.test(text) ? "rtl" : "ltr";
  g.textAlign = center ? "center" : g.direction === "rtl" ? "right" : "left";
  g.fillText(text, center ? width / 2 : g.direction === "rtl" ? width : 0, height / 2, width);
  return { image: canvas, width, height };
};
