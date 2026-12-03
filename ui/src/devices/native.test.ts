import { describe, expect, it, vi } from "vitest";
import { cameraPress, shellScan, type Scan } from "./native";

// The shell, faked: what `shell()` of @ferrum/client answers.
const fake = vi.hoisted(() => ({ shell: {} as unknown }));
vi.mock("@ferrum/client", () => ({ shell: () => fake.shell }));

function run(scan: Scan | null) {
  const seen: string[] = [];
  return cameraPress(
    scan,
    () => void seen.push("dialog"),
    (t) => void seen.push(`code:${t}`),
  ).then(() => seen);
}

describe("the shell's scanner", () => {
  it("the_scan_button_shows_only_when_supported", async () => {
    let asked = 0;
    expect(await run(async () => (asked++, { cancelled: true }))).toEqual([]);
    expect(asked).toBe(1);
    expect(await run(null)).toEqual(["dialog"]);
    // The shell's scanner only where the shell says it supports one.
    const scan = async () => ({ cancelled: true as const });
    fake.shell = { supports: (f: string) => f === "device.scan", device: { scan } };
    expect(shellScan()).not.toBeNull();
    fake.shell = { supports: () => false, device: { scan } };
    expect(shellScan()).toBeNull();
    fake.shell = {};
    expect(shellScan()).toBeNull();
  });

  it("a_scanned_code_adds_the_item_as_typed_entry_does", async () => {
    expect(await run(async () => ({ text: "8901234567890", format: "ean_13" }))).toEqual(["code:8901234567890"]);
  });

  it("a_cancelled_scan_changes_nothing", async () => {
    expect(await run(async () => ({ cancelled: true }))).toEqual([]);
  });

  it("a_failed_shell_scan_falls_back_to_the_camera_dialog", async () => {
    expect(await run(async () => Promise.reject(new Error("the shell failed")))).toEqual(["dialog"]);
  });
});
