import { describe, expect, it } from "vitest";
import { encode, kickOnly, loadEncoder, needsRaster, parseLines, type EncoderLike } from "./escpos";

// The encoder names the browser's ImageData when it loads; tests run without a page.
(globalThis as { ImageData?: unknown }).ImageData ??= class {
  constructor(public data: unknown, public width: number, public height: number) {}
};

const has = (b: Uint8Array, seq: number[]) => Buffer.from(b).indexOf(Buffer.from(seq)) >= 0;
const LINES = "[[c]][[b]]Corner Shop\nNo. POS-1  1 Dec 10:00\n[[b]]Total 132.00\n[[qr:https://shop.test/r/1]]\n[[c]]Thank you\n[[cut]]\n";

describe("escpos", () => {
  it("lines_markers_qr_cut_kick", async () => {
    const lines = parseLines(LINES);
    expect(lines).toEqual([
      { kind: "text", text: "Corner Shop", center: true, bold: true },
      { kind: "text", text: "No. POS-1  1 Dec 10:00", center: false, bold: false },
      { kind: "text", text: "Total 132.00", center: false, bold: true },
      { kind: "qr", data: "https://shop.test/r/1" },
      { kind: "text", text: "Thank you", center: true, bold: false },
      { kind: "cut" },
    ]);
    const make = await loadEncoder();
    const bytes = encode(lines, { columns: 48, kick: "Pin 2" }, make, () => {
      throw new Error("no line here needs drawing");
    });
    const text = Buffer.from(bytes).toString("latin1");
    expect(text).toContain("Corner Shop");
    expect(text).toContain("Total 132.00");
    expect(has(bytes, [0x1b, 0x61, 0x01]), "centred").toBe(true);
    expect(has(bytes, [0x1b, 0x45, 0x01]), "bold").toBe(true);
    expect(has(bytes, [0x1d, 0x28, 0x6b]), "a QR code").toBe(true);
    expect(has(bytes, [0x1b, 0x70, 0x00]), "the drawer's kick on pin 2").toBe(true);
    expect(has(bytes, [0x1d, 0x56]), "one cut").toBe(true);
    expect(Buffer.from(bytes).lastIndexOf(Buffer.from([0x1b, 0x70])) < Buffer.from(bytes).lastIndexOf(Buffer.from([0x1d, 0x56])), "kick before the cut").toBe(true);
    // No kick unless the register said so for this receipt.
    expect(has(encode(lines, { columns: 48 }, make, () => ({ image: null, width: 0, height: 0 })), [0x1b, 0x70])).toBe(false);
    expect(has(kickOnly("Pin 5", make), [0x1b, 0x70, 0x01])).toBe(true);
    expect(kickOnly("None", make).length).toBe(0);
  });

  it("raster_for_devanagari", () => {
    expect(needsRaster("कुल 132.00")).toBe(true);
    expect(needsRaster("المجموع")).toBe(true);
    expect(needsRaster("Total € 132,00 – Größe")).toBe(false);
    expect(needsRaster("Итого 132")).toBe(false);
    const calls: string[] = [];
    const fake: EncoderLike = {
      initialize: () => fake,
      align: () => fake,
      bold: () => fake,
      line: (t) => (calls.push(`line:${t}`), fake),
      qrcode: () => fake,
      image: (_i, w, h) => (calls.push(`image:${w}x${h}`), fake),
      pulse: () => fake,
      cut: () => (calls.push("cut"), fake),
      encode: () => new Uint8Array([1]),
    };
    encode(parseLines("Total 132.00\n[[b]]कुल 132.00\n[[cut]]"), { columns: 48 }, () => fake, (text, o) => {
      calls.push(`draw:${text}:${o.bold}`);
      return { image: {}, width: o.width, height: 24 };
    });
    expect(calls).toEqual(["line:Total 132.00", "draw:कुल 132.00:true", "image:576x24", "cut"]);
  });
});
