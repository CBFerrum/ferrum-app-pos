import { describe, expect, it } from "vitest";
import { follow, show, type Shown } from "./display";

describe("customer display", () => {
  it("display follows BroadcastChannel", async () => {
    const seen: Shown[] = [];
    const stop = follow("p1", (s) => seen.push(s));
    const other: Shown[] = [];
    const stopOther = follow("p2", (s) => other.push(s));
    show("p1", { lines: [{ name: "Widget", qty: 2, amount: "264.00" }], total: "264.00" });
    show("p1", { lines: [], total: "", done: { change: "36.00" } });
    await new Promise((r) => setTimeout(r, 50));
    stop();
    stopOther();
    expect(seen.map((s) => [s.lines.length, s.total, s.done?.change ?? null, s.customer ?? null])).toEqual([
      [1, "264.00", null, null],
      [0, "", "36.00", null],
    ]);
    expect(other).toEqual([]);
  });
});
