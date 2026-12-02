// Only what the till uses of zxing-wasm's reader (its own typing spans many files).
export interface ReadResult {
  isValid: boolean;
  text: string;
  format: string;
}
export function prepareZXingModule(o: { overrides?: { locateFile?: (path: string, prefix: string) => string }; fireImmediately?: boolean }): unknown;
export function readBarcodes(input: ImageData | Blob, options?: { maxNumberOfSymbols?: number; tryHarder?: boolean; formats?: string[] }): Promise<ReadResult[]>;
