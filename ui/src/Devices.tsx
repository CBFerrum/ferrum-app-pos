// The register's devices as this computer reaches them (design S14 B7, "Register settings: Devices"): a receipt printer
// or a scale is paired once by a press (the browser asks which device), then printed to without asking; a test page;
// the drawer opened with no sale (a No Sale: the register records who and why, and asks an approval beyond the
// cashier's limits); the customer display opened in a window for a second screen. Which devices a register has is
// its records' (Register Device); pairing is this computer's own.

import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { errorMessage, routeBase, t as tr, isolate } from "@ferrum/client";
import { Alert, Badge, Button, Dialog, ListSkeleton, StatePanel, toast } from "@ferrum/kit";
import type { Doc } from "@ferrum/records";
import { AskDialog } from "./Approval";
import { str } from "./fmt";
import { forget, pair, paired, reachable, type Outcome, type Route } from "./devices/link";
import { openDrawer, registerDevices } from "./lib/server";
import { allows, type Limits } from "./lib/rights";

const said = (o: Outcome) =>
  o === "printed" ? tr("Sent to the printer.") : o === "not_sent" ? tr("The printer could not be reached: nothing was sent.") : tr("The printer stopped while it was being sent.");

const KIND: Record<string, () => string> = { "Receipt Printer": () => tr("Receipt printer"), Scale: () => tr("Scale"), "Customer Display": () => tr("Customer display") };
const ROUTE: Record<string, () => string> = {
  "Browser USB": () => tr("USB, through this browser"),
  "Browser Serial": () => tr("Serial, through this browser"),
  Gateway: () => tr("Gateway"),
  "Second Screen": () => tr("Second screen"),
};

export default function DevicesDialog({ profile, session, limits, reasons = [], offline, onClose }: { profile: string; session: string; limits: Limits; reasons?: Doc[]; offline: boolean; onClose: () => void }) {
  const devices = useQuery({ queryKey: ["pos-devices", profile], queryFn: ({ signal }) => registerDevices(profile, signal) });
  const [, redraw] = useState(0);
  const [busy, setBusy] = useState<string | null>(null);
  const [drawerOf, setDrawerOf] = useState<Doc | null>(null);
  const noSale = reasons.filter((r) => r.applies_to === "No Sale" && r.disabled !== true);
  const run = async (id: string, work: () => Promise<void>) => {
    setBusy(id);
    try {
      await work();
    } catch (e) {
      toast(errorMessage(e), "error");
    } finally {
      setBusy(null);
      redraw((n) => n + 1);
    }
  };
  const test = (d: Doc) => run(str(d.id), async () => toast(said(await (await import("./devices/print")).testPrint(d, [tr("Test page"), str(d.device_name), new Date().toLocaleString()]))));
  // The register records the No Sale first; only an answer that says so opens the drawer.
  const open = (d: Doc, approval?: string, reason?: string) =>
    run(str(d.id), async () => {
      setDrawerOf(null);
      const r = await openDrawer(session, { device: str(d.id), ...(reason ? { reason } : {}), ...(approval ? { approval } : {}) });
      if (r.kick) toast(said(await (await import("./devices/print")).kick(d)));
    });
  const askOpen = (d: Doc) => (allows(limits, "No Sale") && noSale.length === 0 ? void open(d) : setDrawerOf(d));

  const rows = devices.data?.rows ?? [];
  return (
    <>
      <Dialog open onClose={onClose} title={tr("Devices of this register")}>
        {devices.isPending ? (
          <ListSkeleton rows={3} />
        ) : devices.isError ? (
          <StatePanel kind="failed" error={devices.error} onRetry={() => void devices.refetch()} />
        ) : rows.length === 0 ? (
          <StatePanel kind="empty" title={tr("This register has no devices")}>
            {tr("Receipts print through the browser's print dialog. A manager adds printers, scales and displays under Register Devices.")}
          </StatePanel>
        ) : (
          <ul className="pos-added" aria-label={tr("Devices of this register")}>
            {rows.map((d) => {
              const id = str(d.id);
              const route = str(d.route);
              const browser = route === "Browser USB" || route === "Browser Serial";
              return (
                <li key={id}>
                  <span>
                    <strong>{isolate(str(d.device_name))}</strong> <span className="faint">{(KIND[str(d.kind)] ?? (() => str(d.kind)))()} · {(ROUTE[route] ?? (() => route))()}</span>
                  </span>
                  <span className="pos-edit-actions">
                    {route === "Second Screen" ? (
                      <Button onClick={() => window.open(`${routeBase("pos")}display/${encodeURIComponent(profile)}`, "pos-display", "popup")}>{tr("Open the customer display")}</Button>
                    ) : !browser ? (
                      <span className="faint">{tr("Reached through the gateway")}</span>
                    ) : !reachable(route) ? (
                      <span className="faint">{tr("This browser cannot reach USB or serial devices: use Chrome or Edge, or a gateway.")}</span>
                    ) : paired(id) ? (
                      <>
                        <Badge tone="green">{tr("Paired on this computer")}</Badge>
                        {d.kind === "Receipt Printer" && (
                          <Button loading={busy === id} onClick={() => void test(d)}>
                            {tr("Test print")}
                          </Button>
                        )}
                        {d.kind === "Receipt Printer" && str(d.cash_drawer) && d.cash_drawer !== "None" && (
                          <Button loading={busy === id} disabled={offline} title={offline ? tr("Opening the drawer with no sale needs a connection.") : undefined} onClick={() => askOpen(d)}>
                            {tr("Open the drawer")}
                          </Button>
                        )}
                        <Button variant="ghost" onClick={() => (forget(id), redraw((n) => n + 1))}>
                          {tr("Forget")}
                        </Button>
                      </>
                    ) : (
                      <Button variant="primary" loading={busy === id} onClick={() => void run(id, () => pair(id, route as Route))}>
                        {tr("Pair")}
                      </Button>
                    )}
                  </span>
                </li>
              );
            })}
          </ul>
        )}
        <Alert tone="info">{tr("A drawer opened from the browser is recorded with who opened it and why; the browser cannot stop a till that was changed from sending it.")}</Alert>
      </Dialog>
      {drawerOf && (
        <AskDialog
          session={session}
          sale=""
          title={tr("Open the drawer with no sale")}
          steps={allows(limits, "No Sale") ? [] : [{ act: "No Sale", figure: 0, why: tr("you may not open the drawer without a sale") }]}
          reasons={noSale.length ? noSale : undefined}
          offline={offline}
          onClose={() => setDrawerOf(null)}
          onDone={(ap, reason) => void open(drawerOf, ap[0]?.id, reason)}
        />
      )}
    </>
  );
}
