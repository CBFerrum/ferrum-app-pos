// Receipts in doubt (design S14 B2.4): originals issued to a printer whose till never said what came out (a tab closed
// between issuing and printing), or whose write broke off. Nothing prints again by itself: the person who printed it,
// or a manager, says whether it came out; if not, the sale gets its original back and the next press prints it.

import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import { errorMessage, t as tr, isolate } from "@ferrum/client";
import { Button, ListSkeleton, StatePanel, toast } from "@ferrum/kit";
import type { Doc } from "@ferrum/records";
import { remembered, str, titleOf } from "./fmt";
import { doubtfulReceipts, settleReceipt } from "./lib/server";

/** Issued less than this long ago: the till that issued it may still be printing it. */
export const SETTLING_MS = 2 * 60_000;

export function inDoubt(rows: Doc[], now: number): Doc[] {
  return rows.filter((r) => r.state === "Unknown" || now - Date.parse(str(r.printed_at)) >= SETTLING_MS);
}

export default function DoubtPage() {
  const profile = remembered();
  const list = useQuery({ queryKey: ["pos-doubt", profile], queryFn: ({ signal }) => doubtfulReceipts(profile!, signal), enabled: !!profile });
  const [busy, setBusy] = useState<string | null>(null);
  const settle = async (event: string, printed: boolean) => {
    setBusy(event);
    try {
      await settleReceipt(event, printed ? "printed" : "not_printed");
      toast(printed ? tr("Kept as printed") : tr("The sale has its original back"));
      await list.refetch();
    } catch (e) {
      toast(errorMessage(e), "error");
    } finally {
      setBusy(null);
    }
  };
  if (!profile) return <StatePanel kind="empty" title={tr("Open a register first")} action={<Link to="/">{tr("Go to the till")}</Link>} />;
  if (list.isPending) return <ListSkeleton rows={4} />;
  if (list.isError) return <StatePanel kind="failed" error={list.error} onRetry={() => void list.refetch()} />;
  const rows = inDoubt(list.data.rows, Date.now());
  return (
    <section className="pos-paying" aria-labelledby="doubt-title">
      <h1 id="doubt-title">{tr("Receipts in doubt")}</h1>
      {rows.length === 0 ? (
        <StatePanel kind="empty" title={tr("No receipt is in doubt")} action={<Link to="/">{tr("Go to the till")}</Link>} />
      ) : (
        <ul className="pos-added" aria-label={tr("Receipts in doubt")}>
          {rows.map((r) => (
            <li key={str(r.id)}>
              <span>
                <strong>{isolate(titleOf(r, "pos_invoice"))}</strong> <span className="faint">{isolate(str(r.cashier))} · {isolate(new Date(str(r.printed_at)).toLocaleString())}</span>
              </span>
              <span className="pos-edit-actions">
                <Button loading={busy === str(r.id)} onClick={() => void settle(str(r.id), true)}>
                  {tr("It printed")}
                </Button>
                <Button loading={busy === str(r.id)} onClick={() => void settle(str(r.id), false)}>
                  {tr("It did not print")}
                </Button>
              </span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
