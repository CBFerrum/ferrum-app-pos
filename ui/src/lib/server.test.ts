import { beforeEach, describe, expect, it, vi } from "vitest";

// The answers below are the ones a walk against a running server recorded (gapwalk a4, "Shapes for the
// till"), trimmed to what the till reads; the requests are what that walk sent.
// `answers` are given one per call before `answer`; an Error among them is thrown, as a refusal or a lost connection would be.
const sent = vi.hoisted(() => ({ calls: [] as { path: string; o: Record<string, unknown> }[], answer: undefined as unknown, answers: [] as unknown[] }));
vi.mock("./offline", async (actual) => ({
  ...(await actual<typeof import("./offline")>()),
  till: async (path: string, o: Record<string, unknown> = {}) => {
    sent.calls.push({ path, o });
    const next = sent.answers.length ? sent.answers.shift() : sent.answer;
    if (next instanceof Error) throw next;
    return next;
  },
}));

import { approvalProblem } from "./approval";
import { parseLimits } from "./rights";
import { approve, cardBalance, dropHeld, exchange, handBack, heldSales, holdSale, madeCode, paper, paperOf, paperLines, printReceipt, settleReceipt, reprint, returnPlan, reviewDifference, sendReceipt, setPin, takeOver, voidSale } from "./server";
import { cardProblem } from "./stored";
import { makeCode } from "../Card";

const last = () => sent.calls[sent.calls.length - 1];
const answer = (a: unknown) => (sent.answer = a);

beforeEach(() => {
  sent.calls.length = 0;
  sent.answers.length = 0;
});

describe("what the server was seen to take and answer", () => {
  it("hands the till over and back through the session's take_over and hand_back actions, a new key for each press", async () => {
    answer({ operator: "ravi@walk.test", since: "2026-11-19T05:00:00Z" });
    expect((await takeOver("sess-1", "ravi@walk.test", "13579")).operator).toBe("ravi@walk.test");
    const over = last();
    expect([over.path, over.o.method, over.o.body]).toEqual(["/api/v1/PosOpeningEntry/sess-1/actions/take_over", "POST", { operator: "ravi@walk.test", pin: "13579" }]);
    answer({ operator: null });
    await handBack("sess-1", "4321");
    const back = last();
    expect([back.path, back.o.method, back.o.body]).toEqual(["/api/v1/PosOpeningEntry/sess-1/actions/hand_back", "POST", { pin: "4321" }]);
    expect(typeof over.o.idempotencyKey === "string" && over.o.idempotencyKey !== back.o.idempotencyKey).toBe(true);
  });

  it("approves one act on one sale through the session's approve action: the act as `act`, a new key for each press, the approval read from the answer", async () => {
    answer({ action: "Discount", approval: "01a1ce9d-bb9e-74e2-ac87-4a219f4742cf", approver: "manager@walk.test" });
    const ask = { session: "sess-1", approver: "manager@walk.test", pin: "4321", action: "Discount" as const, amount: "20", reason: "regular customer", sale: "sale-1" };
    expect((await approve(ask)).approval).toBe("01a1ce9d-bb9e-74e2-ac87-4a219f4742cf");
    const { path, o } = last();
    expect(path).toBe("/api/v1/PosOpeningEntry/sess-1/actions/approve");
    expect(o.method).toBe("POST");
    expect(o.body).toEqual({ approver: "manager@walk.test", pin: "4321", act: "Discount", amount: "20", reason: "regular customer", sale: "sale-1" });
    const key = o.idempotencyKey;
    expect(typeof key === "string" && key.length >= 8).toBe(true);
    await approve(ask);
    expect(last().o.idempotencyKey).not.toBe(key);
  });

  it("sets a PIN through the register's set_pin action, with just the PIN and a key", async () => {
    answer({ ok: true });
    expect((await setPin("reg1", "4321")).ok).toBe(true);
    const { path, o } = last();
    expect(path).toBe("/api/v1/PosProfile/reg1/actions/set_pin");
    expect([o.method, o.body, typeof o.idempotencyKey]).toEqual(["POST", { pin: "4321" }, "string"]);
  });

  it("reads a card's balance from the recorded answer, leaving the PIN out when there is none", async () => {
    const recorded = { account: "01a1ce9d-c1c3-7745-8241-97d572a59fa4", balance: "500", expires_on: null, holds: "Money", repeated: false, state: "Active" };
    answer(recorded);
    const card = await cardBalance("gift-mode", "TILL-0001");
    expect(last()).toEqual({ path: "/api/app/pos/balance", o: { method: "POST", body: { mode: "gift-mode", code: "TILL-0001" } } });
    expect(cardProblem(card, 110, "2026-11-12")).toBeNull();
    expect(cardProblem(card, 600, "2026-11-12")).toBe("The card holds 500.");
    await cardBalance("gift-mode", "TILL-0001", "1234");
    expect(last().o.body).toEqual({ mode: "gift-mode", code: "TILL-0001", pin: "1234" });
  });

  it("makes a code through the kind's prove, and reads it from the recorded answer", async () => {
    answer({ proof: "f".repeat(64), code: "40J8-AK2C-8D46-E80M", expires_in_minutes: 5 });
    expect((await madeCode("kind-1")).code).toBe("40J8-AK2C-8D46-E80M");
    expect(last()).toEqual({ path: "/api/v1/StoredValueKind/kind-1/actions/prove", o: { method: "POST", body: { operation: "issue" } } });
    expect(await makeCode("kind-1")).toBe("40J8-AK2C-8D46-E80M");
    // Asked about a code of its own, the server makes none: that is not a card.
    answer({ proof: "f".repeat(64), code: null, expires_in_minutes: 5 });
    await expect(makeCode("kind-1")).rejects.toThrow("The server made no code.");
  });

  it("voids a sale with a reason, and an approval only when there is one", async () => {
    answer({ status: "Cancelled" });
    await voidSale("sale-1", "reason-1", "approval-1");
    expect(last()).toEqual({ path: "/api/v1/PosInvoice/sale-1/actions/void", o: { method: "POST", body: { reason: "reason-1", approval: "approval-1" } } });
    await voidSale("sale-1", "reason-1");
    expect(last().o.body).toEqual({ reason: "reason-1" });
  });

  // The exchange's four steps (pos-2): each half a draft under its own id, the return's action, the sale read back.
  const back = { id: "ret-1", pos_profile: "reg1", return_against: "bought", items: [{ item: "widget", qty: "-1" }], payments: [] };
  const out = { id: "sale-2", pos_profile: "reg1", items: [{ item: "widget", qty: "2" }], payments: [{ mode_of_payment: "cash", amount: "110" }] };

  it("makes an exchange in four steps, each repeatable under its own key, and reads the sale back", async () => {
    const sale = { id: "sale-2", number: "POS-2", status: "Paid", rounded_total: "220", total_taxes: "20", exchange: "ret-1", items: [], payments: [{ mode_of_payment: "cash", amount: "110" }] };
    sent.answers.push({ id: "ret-1" }, { id: "sale-2" }, { return: "ret-1", sale: "sale-2", sale_number: "POS-2", carried: "110", due: "110", refund: "0" }, sale);
    const done = await exchange(back, out);
    expect(sent.calls.map((c) => [c.path, c.o.method ?? "GET", c.o.idempotencyKey])).toEqual([
      ["/api/v1/PosInvoice", "POST", "ret-1"],
      ["/api/v1/PosInvoice", "POST", "sale-2"],
      ["/api/v1/PosInvoice/ret-1/actions/exchange", "POST", "exchange:ret-1"],
      ["/api/v1/PosInvoice/sale-2", "GET", undefined],
    ]);
    expect([sent.calls[0].o.body, sent.calls[1].o.body, sent.calls[2].o.body]).toEqual([{ ...back, is_return: true }, out, { out: "sale-2" }]);
    expect([done.sale.id, done.sale.rounded_total, done.carried, done.due, done.refund, done.return]).toEqual(["sale-2", "220", "110", "110", "0", "ret-1"]);
  });

  it("takes both drafts back when the exchange is refused, and says nothing was exchanged", async () => {
    sent.answers.push({ id: "ret-1" }, { id: "sale-2" }, Object.assign(new Error("insufficient payment: 160 received of 220 due"), { status: 422 }));
    await expect(exchange(back, out)).rejects.toThrow(/nothing was exchanged\. insufficient payment/);
    expect(sent.calls.slice(3).map((c) => [c.path, c.o.method])).toEqual([
      ["/api/v1/PosInvoice/sale-2", "DELETE"],
      ["/api/v1/PosInvoice/ret-1", "DELETE"],
    ]);
  });

  it("keeps the drafts when the server cannot be reached, so pressing again repeats every step", async () => {
    sent.answers.push({ id: "ret-1" }, new TypeError("Failed to fetch"));
    await expect(exchange(back, out)).rejects.toThrow("Failed to fetch");
    expect(sent.calls.some((c) => c.o.method === "DELETE")).toBe(false);
  });
});

describe("held sales at the register (pos-4)", () => {
  it("holds under `held:{key}`, lists the register's newest first, and deletes by key", async () => {
    answer({ id: "k1" });
    await holdSale({ id: "k1", pos_profile: "reg1", held_at: "t", cart: { lines: [] } });
    expect(last()).toEqual({ path: "/api/v1/PosHeldSale", o: { method: "POST", body: { id: "k1", pos_profile: "reg1", held_at: "t", cart: { lines: [] } }, idempotencyKey: "held:k1" } });
    answer({ rows: [] });
    await heldSales("reg1");
    const { path, o } = last();
    expect(path).toBe("/api/v1/PosHeldSale");
    expect(o.query).toEqual({ filters: JSON.stringify({ pos_profile: "reg1" }), fields: "id,cashier,customer,customer_title,held_at,total,cart", limit: 200, sort: "held_at desc" });
    answer(undefined);
    await dropHeld("k 1");
    expect(last()).toEqual({ path: "/api/v1/PosHeldSale/k%201", o: { method: "DELETE" } });
  });
});

describe("what the server was seen to refuse, in the cashier's words", () => {
  it("knows its own words for a wrong PIN, a lockout and a person whose limits do not reach", () => {
    expect(approvalProblem({ status: 422, message: "that person's PIN does not match" }, "m@x.test")).toBe("That PIN does not match. Check it and try again.");
    expect(approvalProblem({ status: 429, message: "too many wrong PINs for m@x.test: try again in 15 minutes" }, "m@x.test")).toMatch(/locked for 15 minutes/);
    expect(approvalProblem({ status: 403, message: "m@x.test may not approve this either" }, "m@x.test")).toMatch(/may not approve this either/);
    expect(approvalProblem({ status: 422, message: "approver: someone else approves what is beyond your own limits" }, "me@x.test")).toMatch(/someone else approves/);
  });

  it("reads the limits the server answered for a cashier", () => {
    const recorded = { change_price: false, discount_amount: "30", discount_percent: "5", open_drawer: false, refund: "50", reprint: true, return_without_receipt: false, void_line: true, void_sale: false };
    expect(parseLimits(recorded)).toEqual({ change_price: false, discount_amount: 30, discount_percent: 5, open_drawer: false, refund: 50, reprint: true, return_without_receipt: false, void_line: true, void_sale: false });
  });
});

describe("what the receipts, the refund plan and the papers take and answer (read from the server's code: src/receipt.rs, src/returns.rs, src/site.rs)", () => {
  it("prints the first receipt through the session's action under the sale's own key, then fetches its paper", async () => {
    answer({ event: "ev-1", kind: "Original" });
    expect((await printReceipt("sess-1", "sale-1")).event).toBe("ev-1");
    expect(last()).toEqual({ path: "/api/v1/PosOpeningEntry/sess-1/actions/print_receipt", o: { method: "POST", body: { sale: "sale-1" }, idempotencyKey: "print:sale-1" } });
    answer("<div>RECEIPT</div>");
    expect(await paper("ev 1")).toBe("<div>RECEIPT</div>");
    expect(last()).toEqual({ path: "/api/app/pos/paper/ev%201", o: { accept: "text/html" } });
    // To a printer: a new key for each press (a replay under the sale's key could name an original since given back).
    answer({ event: "ev-2", kind: "Original", state: "Issued", drawer: true });
    await printReceipt("sess-1", "sale-2", "dev-1");
    const first = last().o as { body: unknown; idempotencyKey: string };
    await printReceipt("sess-1", "sale-2", "dev-1");
    const second = last().o as { idempotencyKey: string };
    expect(first.body).toEqual({ sale: "sale-2", device: "dev-1" });
    expect(first.idempotencyKey.startsWith("print:") || first.idempotencyKey === second.idempotencyKey).toBe(false);
    answer("[[b]]Total 1\n[[cut]]");
    await paperLines("ev-2");
    expect(last()).toEqual({ path: "/api/app/pos/paper/ev-2", o: { query: { format: "text" }, accept: "text/plain" } });
    answer({ state: "Not Printed", original: true });
    await settleReceipt("ev-2", "not_sent");
    expect(last()).toEqual({ path: "/api/v1/PosReceiptEvent/ev-2/actions/settle", o: { method: "POST", body: { outcome: "not_sent" }, idempotencyKey: "settle:ev-2:not_sent" } });
  });

  it("asks for a copy or a gift receipt with the reason and approval it was given, a new key for each press", async () => {
    answer({ event: "ev-2", kind: "Copy", copy_no: 1 });
    expect((await reprint("sess-1", { sale: "s1", kind: "copy", reason: "r1", approval: "ap1" })).copy_no).toBe(1);
    const { path, o } = last();
    expect([path, o.method, o.body]).toEqual(["/api/v1/PosOpeningEntry/sess-1/actions/reprint", "POST", { sale: "s1", kind: "copy", reason: "r1", approval: "ap1" }]);
    await reprint("sess-1", { sale: "s1", kind: "gift" });
    expect([typeof o.idempotencyKey, last().o.idempotencyKey === o.idempotencyKey]).toEqual(["string", false]);
  });

  it("sends the receipt by message with the consent the buyer chose, under the key it is given", async () => {
    answer({ event: "e1", channels: ["email"], attached: false });
    expect((await sendReceipt("sess-1", { sale: "s1", to: "a@b.test", consent: "opt_in" }, "send-key-1")).channels).toEqual(["email"]);
    expect(last()).toEqual({ path: "/api/v1/PosOpeningEntry/sess-1/actions/send_receipt", o: { method: "POST", body: { sale: "s1", to: "a@b.test", consent: "opt_in" }, idempotencyKey: "send-key-1" } });
  });

  it("asks the register to plan a refund for lines and quantities", async () => {
    answer({ total: "120.00", refunds: [{ mode: "m-card", name: "Card", kind: "Bank", amount: "100.00" }, { mode: "m-cash", name: "Cash", kind: "Cash", amount: "20.00" }], unplaced: "0.00" });
    const plan = await returnPlan("reg1", "s1", [{ line: "l1", qty: "2", condition: "Damaged" }]);
    expect(last()).toEqual({ path: "/api/app/pos/returns/s1/plan", o: { method: "POST", body: { profile: "reg1", lines: [{ line: "l1", qty: "2", condition: "Damaged" }] }, signal: undefined } });
    expect(plan.refunds.map((r) => [r.mode, r.amount])).toEqual([["m-card", "100.00"], ["m-cash", "20.00"]]);
  });

  it("asks the register to plan an exchange with the goods going out, and takes what it says of the difference as it is", async () => {
    // What the server's plan answers for 120.00 coming back and 100.00 going out (returns.rs `plan`): only the 20.00 left is planned onto ways of paying.
    answer({ total: "120.00", exchange: { out_total: "100.00", carried: "100.00", due: "0.00", refund: "20.00" }, refunds: [{ mode: "m-cash", name: "Cash", kind: "Cash", amount: "20.00" }], unplaced: "0.00" });
    const out = [{ item: "i9", qty: "1" }];
    const plan = await returnPlan("reg1", "s1", [{ line: "l1", qty: "1" }], out);
    expect(last().o.body).toEqual({ profile: "reg1", lines: [{ line: "l1", qty: "1" }], out });
    expect([plan.exchange?.out_total, plan.exchange?.due, plan.exchange?.refund, plan.refunds.length]).toEqual(["100.00", "0.00", "20.00", 1]);
    // A return alone sends no `out`, and the register answers no exchange.
    answer({ total: "120.00", exchange: null, refunds: [], unplaced: "0.00" });
    expect((await returnPlan("reg1", "s1", [{ line: "l1", qty: "1" }])).exchange).toBeNull();
    expect(Object.keys(last().o.body as object)).toEqual(["profile", "lines"]);
  });

  it("prints a closing by the shift template and a movement by the cash slip, and reviews a difference", async () => {
    answer("<div>SHIFT REPORT</div>");
    await paperOf("PosClosingEntry", "c1", "pos.shift_report");
    expect(last()).toEqual({ path: "/api/v1/PosClosingEntry/c1/print", o: { query: { template: "pos.shift_report", format: "html" }, accept: "text/html" } });
    await reviewDifference("d1", "Till was a day old");
    expect(last().o).toEqual({ method: "POST", body: { resolution: "Till was a day old" } });
  });
});
