// Reading a barcode with the camera (design S14 B2.1): the browser's own BarcodeDetector where it has one (Chrome on
// Android and macOS), else zxing-wasm (vendored, `../vendor/zxing-wasm`), loaded only when the camera button is pressed,
// its WebAssembly from this app, never from a public CDN.

type Source = ImageData;
export type Read = (frame: Source) => Promise<string[]>;

interface Detector { detect(src: Source): Promise<{ rawValue: string }[]> }
type DetectorClass = new (o?: { formats?: string[] }) => Detector;

/** zxing-wasm's reader, prepared to fetch its WebAssembly from the vendored copy. */
export async function zxing(): Promise<Read> {
  const z = await import("../vendor/zxing-wasm/reader/index.js");
  const wasm = new URL("../vendor/zxing-wasm/zxing_reader.wasm", import.meta.url).href;
  z.prepareZXingModule({ overrides: { locateFile: (path: string, prefix: string) => (path.endsWith(".wasm") ? wasm : prefix + path) }, fireImmediately: false });
  return async (frame) => (await z.readBarcodes(frame, { maxNumberOfSymbols: 1, tryHarder: true })).filter((r) => r.isValid).map((r) => r.text);
}

/** How this browser reads a frame: its detector when it has one, else `fallback` (zxing). */
export async function reader(fallback: () => Promise<Read> = zxing): Promise<Read> {
  const BD = (globalThis as { BarcodeDetector?: DetectorClass }).BarcodeDetector;
  if (BD) {
    const d = new BD();
    return async (frame) => (await d.detect(frame)).map((b) => b.rawValue);
  }
  return fallback();
}
