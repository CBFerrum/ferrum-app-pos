import { describe, expect, it } from "vitest";
import { parseWeight } from "./scale";

describe("scale", () => {
  it("stable_reading_parsed", () => {
    // A scale that marks a stable reading with S and a moving one with U.
    const pattern = "(?<stable>S)?U?\\s*(?<weight>[0-9.,]+)\\s*kg";
    expect(parseWeight("U 0.512kg\r\nU 0.518kg\r\n", pattern)).toBeNull();
    expect(parseWeight("U 0.512kg\r\nS 0.520kg\r\nU 0.6", pattern)).toBe("0.520");
    // Without a `stable` group any reading counts; the last whole one wins; a comma is a decimal point.
    expect(parseWeight("ST,GS,  001,25kg\r\nST,GS,  001,30kg\r\n", "ST,GS,\\s*(?<weight>[0-9.,]+)kg")).toBe("1.30");
    // Nothing, zero, or a pattern that is not one.
    expect(parseWeight("ST,GS,  000.00kg", "ST,GS,\\s*(?<weight>[0-9.,]+)kg")).toBeNull();
    expect(parseWeight("S 1.0kg", "(")).toBeNull();
    expect(parseWeight("S 1.0kg", "S (\\d)")).toBeNull();
  });
});
