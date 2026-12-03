import { describe, expect, it } from "vitest";
import { answer, printOriginal, type PrintCalls } from "./receipt";
import type { Outcome } from "./link";

const printer = { id: "d1", cash_drawer: "Pin 2" };

function calls(outcome: Outcome | "throws-lines", issued: { state?: string; drawer?: boolean } = { state: "Issued", drawer: true }) {
  const said: string[] = [];
  const c: PrintCalls = {
    issue: async (d) => (said.push(`issue:${d}`), { event: "e1", kind: "Original", ...issued }),
    lines: async () => {
      if (outcome === "throws-lines") throw new Error("offline");
      return "Total 1\n[[cut]]";
    },
    encode: async (_t, kick) => (said.push(`encode:${kick}`), new Uint8Array([1, 2])),
    send: async () => (said.push("send"), outcome as Outcome),
    settle: async (e, o) => said.push(`settle:${e}:${o}`),
  };
  return { c, said };
}

describe("printing an original", () => {
  it("not_sent_before_write", async () => {
    // The printer could not be opened: nothing left the till, the original is the sale's again.
    const a = calls("not_sent");
    expect(await printOriginal(printer, a.c)).toEqual({ outcome: "not_sent", event: "e1" });
    expect(a.said).toEqual(["issue:d1", "encode:Pin 2", "send", "settle:e1:not_sent"]);
    // The lines never came: nothing was written either.
    const b = calls("throws-lines");
    expect((await printOriginal(printer, b.c)).outcome).toBe("not_sent");
    expect(b.said).toEqual(["issue:d1", "settle:e1:not_sent"]);
  });

  it("print_unknown_asks_person", async () => {
    const a = calls("unknown");
    const got = await printOriginal(printer, a.c);
    expect(got.outcome).toBe("unknown");
    expect(a.said.at(-1)).toBe("settle:e1:unknown");
    // The person says; only then is it settled as printed or not printed.
    await answer(got.event, false, a.c.settle);
    expect(a.said.at(-1)).toBe("settle:e1:not_printed");
  });

  it("gateway_sent_is_settled_by_the_ledger: the till settles nothing it handed to the gateway", async () => {
    const a = calls("sent");
    expect((await printOriginal(printer, a.c)).outcome).toBe("sent");
    expect(a.said).toEqual(["issue:d1", "encode:Pin 2", "send"]);
  });

  it("kicks only when the register says so, and writes nothing a device printed", async () => {
    const a = calls("printed", { state: "Issued", drawer: false });
    await printOriginal(printer, a.c);
    expect(a.said).toContain("encode:null");
    const b = calls("printed", { state: "Printed" });
    expect(await printOriginal(printer, b.c)).toEqual({ outcome: "printed", event: "e1" });
    expect(b.said).toEqual(["issue:d1"]);
  });
});
