import { describe, expect, it } from "vitest";
import { cameraPress, type Scan } from "./native";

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
