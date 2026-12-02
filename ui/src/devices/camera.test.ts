import { afterEach, describe, expect, it } from "vitest";
import { reader } from "./camera";

const frame = { data: new Uint8ClampedArray(4), width: 1, height: 1 } as unknown as ImageData;

describe("camera", () => {
  afterEach(() => {
    delete (globalThis as { BarcodeDetector?: unknown }).BarcodeDetector;
  });

  it("camera_falls_back_without_detector", async () => {
    let loaded = 0;
    const read = await reader(async () => (loaded++, async () => ["8901234567890"]));
    expect(loaded).toBe(1);
    expect(await read(frame)).toEqual(["8901234567890"]);
  });

  it("uses the browser's detector where it has one, and never loads zxing", async () => {
    (globalThis as { BarcodeDetector?: unknown }).BarcodeDetector = class {
      async detect() {
        return [{ rawValue: "4006381333931" }];
      }
    };
    let loaded = 0;
    const read = await reader(async () => (loaded++, async () => []));
    expect(loaded).toBe(0);
    expect(await read(frame)).toEqual(["4006381333931"]);
  });
});
