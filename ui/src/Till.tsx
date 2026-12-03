// The till: a touch-first screen for a cashier with a queue. The scan box is always ready (a
// hardware scanner types into it wherever focus was); a code sells at once from the register's price
// book, which is on the device, and from the server when the book does not know it. The sale on
// screen survives a reload, a basket can be held while the next customer is served, and a sale that
// cannot be sent waits on the device (hooks.ts, lib/pos.ts) and goes when the connection is back, so
// a dropped network never costs a sale. Prices, taxes and totals are the server's (`_calc`), or, while
// it cannot be reached, the server's own engine run on the price book. What the cashier may do on
// their own is the server's too (`/limits`, kept for offline): beyond it another person approves with
// their PIN (Approval.tsx), which needs the connection, and a line taken off after it was rung is
// recorded with a reason.

import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Camera, CloudOff, Lock, ScanBarcode, Scale, Store, WifiOff } from "lucide-react";
import { Component, lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type FormEvent, type ReactNode } from "react";
import { useNavigate } from "react-router";
import { docPath, errorMessage, formatDecimal, formatMoment, newKey, shell, t as tr, isolate } from "@ferrum/client";
import { Alert, Badge, Button, confirmDialog, Dialog, ListSkeleton, Menu, MenuItem, SaveStatus, Spinner, StatePanel, TabPanel, Tabs, toast, useDebounced, useShellTitle, placed } from "@ferrum/kit";
import { Problem } from "./ui";
import { LinkInput, type Doc } from "@ferrum/records";
import { SetPinDialog, useAsk } from "./Approval";
import { CartLines, SaleDiscount, Totals, type Base } from "./Cart";
import { HeldDialog, KeysDialog } from "./Held";
import { PayDialog, ReceiptDialog } from "./Pay";
import { Currency, fine, myEmail, num, str, titleOf, useMoney } from "./fmt";
import { useCalc, useOutbox } from "./hooks";
import { fromServer, heldBody, loadCart, loadGone, loadHeld, mergeHeld, ownerOf, putAside, saveCart, saveGone, saveHeld, takeHeld, totalOf, type Customer, type HeldSale } from "./lib/held";
import { listPrices, scanBook, searchBook, serverDown, till, unreachable, type PriceBook } from "./lib/offline";
import { momentIn, notAvailable } from "./lib/pricing";
import { tally } from "./lib/pay";
import { addItem, adjustLine, carriesCard, invoiceBody, keptReceipt, offlineSale, parseScan, setQty, withMethodNames, type Buyer, type CartLine, type LineCards, type QueuedSale, type Tender, type Voided } from "./lib/pos";
import { allows, asksFor, beyond, lineProblem, rightsOf, type Approval, type Ask, type Limits, type LineAsk } from "./lib/rights";
import { clock, clockAvailable, dropHeld, HELD_PAGE, heldSales, holdSale, registerDevices, type ClockAnswer } from "./lib/server";
import { clockItems, clockSaid, wantsPlace } from "./lib/clock";
import { paired, reachable } from "./devices/link";
import { cameraPress, shellScan } from "./devices/native";
import { show } from "./lib/display";
import { groupOf, tabsOf, under, type Group } from "./lib/groups";
import { tilesOf } from "./lib/variants";
import { VariantDialog } from "./Variants";
import { LockScreen } from "./Lock";
import { isLocked, keepLocked, peopleOf } from "./lib/serving";
import { denominations } from "./lib/shift";

// Returns need the server, and are not needed to sell: they load when first asked for.
const ReturnDesk = lazy(() => import("./Returns"));
const DevicesDialog = lazy(() => import("./Devices"));
const CameraDialog = lazy(() => import("./Camera"));

/** The return desk's dialog, drawn while its code loads: an overlay, so the till behind it does not move. */
function ReturnsLoading({ onClose, title = tr("Return goods") }: { onClose: () => void; title?: string }) {
  return (
    <Dialog open wide onClose={onClose} title={title}>
      <ListSkeleton rows={4} />
    </Dialog>
  );
}

/** A part that failed to load (the connection dropped between asking and getting it) must not take
 *  the sale on screen with it: it is dropped, and the cashier told. */
class Guard extends Component<{ onError: () => void; children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  componentDidCatch() {
    this.props.onError();
  }
  render() {
    return this.state.failed ? null : this.props.children;
  }
}

interface ListResponse {
  rows: Doc[];
}

const list = (entity: string, query: Record<string, string | number | boolean | undefined>, signal?: AbortSignal) => till<ListResponse>(docPath(entity), { query, signal });

/** The "All" tab (no group's id is this word). */
const ALL = "all";

/** The tiles and their empty panel: the picked tab's panel when there are tabs, as they were otherwise. */
function GroupPanel({ tab, children }: { tab: string | null; children: ReactNode }) {
  return tab === null ? <>{children}</> : <TabPanel id="pos-groups" tab={tab}>{children}</TabPanel>;
}

/** Said when a sale that had a card on it comes back: the code was never kept. */
const cardAgain = () => tr("This sale had a card on a line. The code was not kept: scan or type it again before paying.");

type Dialog = null | "pay" | "held" | "returns" | "keys" | "pin" | "variant" | "devices" | "camera";

export interface TillProps {
  profile: Doc;
  /** The open session; `operator`: who serves at its till when it is not the session's cashier. */
  session: { id: string; number: string; operator?: string | null };
  modes: Doc[];
  book: PriceBook | null;
  manager: boolean;
  /** What the person may do on their own (`/limits`); until it is known, the register's own switches. */
  limits?: Limits;
  /** The business's reasons for voiding and returning. */
  reasons?: Doc[];
  /** The item groups, for the tabs above the tiles (none: no tabs). */
  groups?: Doc[];
  /** The server could not be reached when this register was opened. */
  offline: boolean;
  onSwitch?: () => void;
}

export function Till({ profile, session, modes, book, manager, limits: known, reasons = [], groups: groupRows = [], offline, onSwitch }: TillProps) {
  useShellTitle(tr("Till"));
  const qc = useQueryClient();
  const navigate = useNavigate();
  const email = myEmail();
  const profileId = str(profile.id);
  const owner = ownerOf(profileId, email);
  const precision = book?.precision ?? 2;
  const code = book?.currency || titleOf(profile, "currency");
  const money = useMemo(() => (v: unknown) => formatDecimal(v ?? 0, precision), [precision]);
  const limits = useMemo(() => known ?? rightsOf(profile, manager), [known, profile, manager]);
  const steps = useMemo(() => denominations(code).quick, [code]);

  // The sale in progress and the sales on hold are the device's: they come back after a reload.
  const restored = useMemo(() => loadCart(owner), [owner]);
  const [lines, setLines] = useState<CartLine[]>(restored?.lines ?? []);
  const [customer, setCustomer] = useState<Customer>(restored?.customer ?? { id: null });
  const saleKey = useRef(restored?.key ?? newKey());
  const [approvals, setApprovals] = useState<Approval[]>(restored?.approvals ?? []);
  const [voided, setVoided] = useState<Voided[]>(restored?.voided ?? []);
  // The registration the buyer gave and the promotion codes: the server finds the buyer and checks the codes when it prices the sale.
  const [buyer, setBuyer] = useState<Buyer | null>(restored?.buyer ?? null);
  const [codes, setCodes] = useState<string[]>(restored?.codes ?? []);
  // The discount on the whole sale as applied (a percent as typed; empty for none): held, restored and sent with the sale.
  const [discount, setDiscount] = useState(restored?.discount ?? "");
  // A card's code and PIN: in memory for this sale only, never saved, held or queued.
  const [cards, setCards] = useState<LineCards>({});
  const [held, setHeld] = useState<HeldSale[]>(() => loadHeld(owner));
  const [selected, setSelected] = useState<string | null>(restored?.lines.at(-1)?.key ?? null);
  const [editing, setEditing] = useState<string | null>(null);
  // The register's devices (online; kept while offline): a scale paired on this computer weighs the selected line.
  const devices = useQuery({ queryKey: ["pos-devices", str(profile.id)], queryFn: ({ signal }) => registerDevices(str(profile.id), signal), staleTime: 300_000, retry: false });
  const scale = useMemo(() => (devices.data?.rows ?? []).find((d) => d.kind === "Scale" && reachable(str(d.route)) && paired(str(d.id))) ?? null, [devices.data]);
  const [weighing, setWeighing] = useState(false);
  // Clock in and out (HR's check-in, where the connector with HR is installed): asked once when the till opens.
  const clocking = useQuery({ queryKey: ["pos-clock"], queryFn: clockAvailable, staleTime: Infinity, retry: false });
  const [clockNote, setClockNote] = useState<{ tone: "success" | "error"; text: string; place?: "IN" | "OUT" } | null>(null);
  const press = async (logType: "IN" | "OUT", position?: { latitude: string; longitude: string; accuracy: string }) => {
    try {
      const done: ClockAnswer = await clock(profileId, logType, position);
      setClockNote({ tone: "success", text: clockSaid(done) });
    } catch (e) {
      setClockNote({ tone: "error", text: errorMessage(e), ...(wantsPlace(e) && !position ? { place: logType } : {}) });
    }
  };
  const sendPlace = async (logType: "IN" | "OUT") => {
    const { devicePosition } = await import("./lib/position");
    const at = await devicePosition();
    if (!at) setClockNote({ tone: "error", text: tr("This device gave no position") });
    else await press(logType, at);
  };
  const [search, setSearch] = useState("");
  const [dialog, setDialog] = useState<Dialog>(null);
  // The template whose variants the chooser lists (its tile's name with it).
  const [choosing, setChoosing] = useState<{ template: string; name: string } | null>(null);
  const [receipt, setReceipt] = useState<Doc | null>(null);
  // Someone else serving at this till by their PIN (`take_over`), and whether the till is locked (it stays locked across a
  // reload). The session's cashier answers for the drawer whoever serves.
  const [serving, setServing] = useState<string | null>(session.operator ?? null);
  useEffect(() => setServing(session.operator ?? null), [session.operator]);
  const [locked, setLocked] = useState(() => isLocked(session.id));
  const lock = () => {
    keepLocked(session.id, true);
    setDialog(null);
    setLocked(true);
  };
  const unlock = (who: string | null) => {
    keepLocked(session.id, false);
    setServing(who);
    setLocked(false);
    // What the till may do now: the narrower limits while someone else serves, the cashier's own once they are back.
    void qc.invalidateQueries({ queryKey: ["pos", "limits"] });
    void qc.invalidateQueries({ queryKey: ["pos", "session"] });
  };
  const scan = useRef<HTMLInputElement>(null);
  const outbox = useOutbox();
  // Whether a card's code is on a line: kept aside or reloaded, the sale says the card is to be asked for again, never the code.
  const cardOn = Object.values(cards).some((c) => !!c.code);
  useEffect(() => {
    saveCart(owner, { lines, customer, key: saleKey.current, approvals, voided, buyer, codes, ...(discount ? { discount } : {}), ...(cardOn ? { cardAgain: true } : {}) });
  }, [owner, lines, customer, approvals, voided, buyer, codes, discount, cardOn]);
  useEffect(() => {
    if (restored?.cardAgain) toast(cardAgain(), "error");
  }, [restored]);

  const focusScan = useCallback(() => {
    if (fine()) scan.current?.focus();
  }, []);

  // ── items ──
  const groups = ((profile.item_groups as Doc[] | undefined) ?? []).map((g) => str(g.item_group)).filter(Boolean);
  // The tabs above the tiles: the register's groups, or the tree's first level; fewer than two, none. The pick is the till's
  // own, never kept; a tab shows its group's items and its sub-groups', within what the register shows.
  const tree = groupRows.map(groupOf).filter((g): g is Group => g !== null);
  const tabs = tabsOf(tree, groups);
  const [tab, setTab] = useState<string | null>(null);
  const picked = tabs.length > 1 ? (tabs.find((g) => g.id === tab) ?? null) : null;
  const inTab = picked ? [...under(tree, picked.id)].filter((g) => !groups.length || groups.includes(g)) : null;
  const q = useDebounced(search.trim(), 200);
  const items = useQuery({
    queryKey: ["pos", "items", profileId, q, picked?.id ?? null],
    queryFn: async ({ signal }) => {
      const fromBook = (): ListResponse => ({ rows: searchBook(book!, q, 30, inTab ? new Set(inTab) : undefined).map((i) => ({ id: i.id, item_code: i.code, item_name: i.name, barcode: i.barcode })) });
      if (book && serverDown()) return fromBook();
      try {
        return await list(
          "Item",
          {
            search: q || undefined,
            fields: "id,item_code,item_name,barcode,standard_rate",
            filters: JSON.stringify({ disabled: false, ...(inTab ? { item_group: ["in", inTab] } : groups.length ? { item_group: ["in", groups] } : {}) }),
            limit: 30,
            sort: "item_name asc",
          },
          signal,
        );
      } catch (e) {
        if (!unreachable(e) || !book) throw e;
        return fromBook();
      }
    },
    staleTime: 60_000,
    retry: false,
  });
  // ── totals ──
  // With an approval the preview is the sale itself (the approval is for this sale's own id).
  const body = useMemo(
    () =>
      lines.length
        ? invoiceBody({
            id: approvals.length ? saleKey.current : undefined,
            profile: profileId,
            session: session.id,
            customer: customer.id,
            lines: lines.map(({ note: _note, ...l }) => l),
            tenders: [],
            approvals: approvals.map((a) => a.id),
            cards,
            buyer,
            codes,
            discount,
          })
        : null,
    [lines, customer.id, profileId, session.id, approvals, cards, buyer, codes, discount],
  );
  const calc = useCalc(body, lines, book);
  const priced = useMemo(() => (calc.doc?.items as Doc[] | undefined) ?? [], [calc.doc]);
  const grand = num(calc.doc?.grand_total);
  const due = num(calc.doc?.rounded_total ?? calc.doc?.grand_total);
  // The customer display follows the cart: names, quantities, amounts and the total, nothing about the customer.
  useEffect(() => {
    show(profileId, { lines: lines.map((l, i) => ({ name: l.item_name, qty: l.qty, amount: money(priced[i]?.amount ?? "") })), total: lines.length ? money(due) : "", done: null });
  }, [profileId, lines, priced, due, money]);
  // A line that sells or tops up a card needs the card's code before the sale can be paid.
  const noCard = lines.find((l, i) => priced[i]?.item === l.item && str(priced[i].stored_value_kind) && !cards[l.key]?.code);
  const ready = lines.length > 0 && !calc.pending && !calc.error && !!calc.doc && !noCard;
  // A buyer the server found for their registration is a named customer, whoever the till had picked.
  const found = buyer && calc.doc && !calc.error && str(calc.doc.customer) && str(calc.doc.customer) !== str(profile.customer) ? str(calc.doc.customer) : null;
  // A register with no customer of its own has no walk-in buyer: someone is chosen (or found by their registration) before a sale is paid, the server refuses it otherwise.
  const hasWalkIn = !!str(profile.customer);
  const noBuyer = !hasWalkIn && !found && !customer.id;
  const walkIn = hasWalkIn && !found && (!customer.id || customer.id === str(profile.customer));
  const away = offline || !!calc.offline;
  // What the snapshot lists the items shown and the lines rung at, and the discount their pricing rule gives (asked of the pricing engine): only where the server's prices are not at hand, so the engine is not loaded for nothing.
  const [listed, setListed] = useState(new Map<string, { list: string; rule: string }>());
  const wanted = [...(items.data?.rows ?? []).map((r) => str(r.id)), ...lines.map((l) => l.item)].sort().join(",");
  const needed = !!book && (away || serverDown() || !!calc.error);
  useEffect(() => {
    if (!book || !wanted || !needed) return setListed(new Map());
    let live = true;
    void listPrices(book, wanted.split(",")).then((m) => live && setListed(m));
    return () => {
      live = false;
    };
  }, [book, wanted, needed]);

  const asker = useAsk(session.id, () => away || serverDown());
  const anyOpen = dialog !== null || receipt !== null || asker.open || locked;
  useEffect(() => {
    if (!anyOpen) focusScan();
  }, [anyOpen, focusScan]);

  // What each line was priced from (the list price and the rule's discount), learned from lines the
  // cashier has not changed, else from the price book: the cap on a discount is measured against it.
  const learned = useRef(new Map<string, Base>());
  useEffect(() => {
    lines.forEach((l, i) => {
      const p = priced[i];
      if (!p || p.item !== l.item || l.price || l.discount) return;
      learned.current.set(l.item, { list: num(p.price_list_rate), rule: num(p.discount_percent) });
    });
  }, [priced, lines]);
  const baseOf = (l: CartLine): Base | null => {
    const known = learned.current.get(l.item);
    if (known && known.list > 0) return known;
    const b = listed.get(l.item);
    return b ? { list: num(b.list), rule: num(b.rule) } : null;
  };

  // When the server refuses the sale as beyond the person's limits (the whole sale's discount, a
  // cart that came back from a reload), the same sum shows what to ask for.
  // What the lines ask of the limits, priced from what is known of each; null while a line's list price is not known yet.
  const lineAsks = (): LineAsk[] | null => {
    const asks: LineAsk[] = [];
    for (const l of lines) {
      const b = baseOf(l);
      if (!b) return null;
      asks.push({ qty: l.qty, list: b.list, rule: b.rule, price: l.price ? Number(l.price) : undefined, discount: l.discount ? Number(l.discount) : undefined });
    }
    return asks;
  };
  const saleAsks: Ask[] = (() => {
    if (!calc.error || !lines.length) return [];
    const asks = lineAsks();
    return asks ? asksFor(beyond(limits, asks, Number(discount) || 0), approvals) : [];
  })();
  // The discount on the whole sale counts with the lines' against the limits: what goes past them is applied once another
  // person approves it. A line whose list price is not known yet leaves the judging to the server.
  const applyDiscount = (value: string) => {
    if (value && lineProblem({ discount: value })) return;
    const asks = lineAsks();
    const need = asks ? asksFor(beyond(limits, asks, Number(value) || 0), approvals) : [];
    if (!need.length) return setDiscount(value);
    asker.ask({
      title: tr("Approval for this sale"),
      sale: saleKey.current,
      steps: need,
      done: (got) => {
        setApprovals((a) => [...a, ...got]);
        setDiscount(value);
      },
    });
  };

  // ── changing the sale ──
  const add = useCallback((item: { id: string; name: string }, qty = 1) => {
    setLines((l) => addItem(l, item, qty));
    setSelected(item.id);
  }, []);
  const clearSale = useCallback(() => {
    setLines([]);
    setCustomer({ id: null });
    setSelected(null);
    setEditing(null);
    setSearch("");
    setApprovals([]);
    setVoided([]);
    setCards({});
    setBuyer(null);
    setCodes([]);
    setDiscount("");
    saleKey.current = newKey();
  }, []);
  const changeQty = (key: string, qty: number) => setLines((l) => setQty(l, key, qty));
  const take = (key: string, gone?: Voided, got: Approval[] = []) => {
    setLines((l) => l.filter((x) => x.key !== key));
    setCards(({ [key]: _gone, ...rest }) => rest);
    if (gone) setVoided((v) => [...v, gone]);
    if (got.length) setApprovals((a) => [...a, ...got]);
    setEditing(null);
    setSelected(null);
  };
  // A line already rung is taken off with a reason from the business's list, kept with the sale; a
  // person whose limits do not allow it gets another person's approval first.
  const remove = (key: string) => {
    const at = lines.findIndex((l) => l.key === key);
    const line = lines[at];
    if (!line) return;
    const why = reasons.filter((r) => r.applies_to === "Void" && r.disabled !== true);
    // With no reasons set up there is nothing to record it under: it comes off as it always did.
    if (!why.length) return take(key);
    const steps: Ask[] = allows(limits, "Void Line") || approvals.some((a) => a.act === "Void Line") ? [] : [{ act: "Void Line", figure: 0, why: tr("you may not take lines off a sale") }];
    asker.ask({
      title: tr("Take {item_name} off the sale", { item_name: line.item_name }),
      sale: saleKey.current,
      steps,
      reasons: why,
      done: (got, reason) => take(key, { item: line.item, item_name: line.item_name, qty: line.qty, amount: str(priced[at]?.item === line.item ? priced[at].amount : "0") || "0", reason: reason ?? "" }, got),
    });
  };

  // A scan: the price book answers at once; the server is asked when it does not know the code.
  const onScan = (e: FormEvent) => {
    e.preventDefault();
    void scanText(search);
  };
  // The selected line's quantity from the scale: a stable reading, or the cashier types it (the line says which).
  const weigh = async () => {
    const key = selected;
    if (!scale || !key || weighing) return;
    setWeighing(true);
    try {
      const { readScale } = await import("./devices/scale");
      const r = await readScale(scale);
      setLines((ls) => ls.map((l) => (l.key === key ? { ...l, qty: Number(r.weight), weight: "Scale" } : l)));
    } catch {
      setLines((ls) => ls.map((l) => (l.key === key ? { ...l, weight: "Typed" } : l)));
      setEditing(key);
      toast(tr("The scale did not settle: type the weight on the line."), "error");
    } finally {
      setWeighing(false);
    }
  };
  // What the scan box, or the camera, read.
  const scanText = async (raw: string) => {
    const { qty, code: text } = parseScan(raw);
    if (!text) return;
    const hit = book ? scanBook(book, text) : null;
    if (hit) {
      add({ id: hit.item.id, name: hit.item.name || hit.item.code }, hit.qty * qty);
      setSearch("");
      return;
    }
    if (serverDown()) {
      toast(book ? tr("Nothing on this device matches “{text}”", { text }) : notAvailable(), "error");
      return;
    }
    try {
      const packs = await list("ItemBarcode", { filters: JSON.stringify({ barcode: text }), fields: "id,item,qty", titles: true, limit: 1 });
      const pack = packs.rows[0];
      if (pack) {
        add({ id: str(pack.item), name: titleOf(pack, "item") }, (num(pack.qty) || 1) * qty);
        setSearch("");
        return;
      }
      const found = await list("Item", { search: text, fields: "id,item_code,item_name,barcode", filters: JSON.stringify({ disabled: false }), limit: 10 });
      const exact = found.rows.filter((r) => str(r.barcode) === text || str(r.item_code).toLowerCase() === text.toLowerCase());
      const one = exact.length === 1 ? exact[0] : found.rows.length === 1 ? found.rows[0] : undefined;
      if (one) {
        add({ id: str(one.id), name: str(one.item_name) || str(one.item_code) }, qty);
        setSearch("");
      } else if (!found.rows.length) toast(tr("Nothing matches “{text}”", { text }), "error");
    } catch (err) {
      toast(unreachable(err) ? tr("No connection, and nothing on this device matches.") : errorMessage(err), "error");
    }
  };

  // ── hold and resume ──
  // A held sale is the device's first, then the register's too (`PosHeldSale`), so the cashier's other tills and a manager
  // see it. Resuming one the register has deletes it there first: one till only takes it.
  const now = () => new Date().toISOString();
  const [remote, setRemote] = useState<HeldSale[]>([]);
  const [heldNote, setHeldNote] = useState<"loading" | "away" | null>(null);
  const shownHeld = mergeHeld(held, remote, loadGone(owner), false).shown;
  const current = (): HeldSale => ({ lines, customer, key: saleKey.current, approvals, voided, buyer, codes, ...(discount ? { discount } : {}), ...(cardOn ? { cardAgain: true } : {}), at: now(), ...(totalOf(calc.doc) ? { total: totalOf(calc.doc) } : {}) });
  // Marks a held sale as the register's once it has it.
  const sentOne = (key: string) => {
    const next = loadHeld(owner).map((x) => (x.key === key ? { ...x, sent: true } : x));
    if (saveHeld(owner, next)) setHeld(next);
  };
  const push = async (sale: HeldSale): Promise<void> => {
    try {
      await holdSale(heldBody(sale, profileId));
      sentOne(sale.key);
    } catch (e) {
      if ((e as { status?: number }).status === 409) return sentOne(sale.key);
      if (unreachable(e)) return void toast(tr("It is on this device and reaches the register when the connection is back."));
      toast(errorMessage(e), "error");
    }
  };
  // What is not sent goes, what was taken here is deleted there, and the register's list is read: on opening, when the
  // connection comes back and every 15 seconds, never two at once. Out of reach, the device's own rows are shown.
  const syncing = useRef(false);
  const syncHeld = useCallback(async () => {
    if (syncing.current || !navigator.onLine) return;
    syncing.current = true;
    setHeldNote((n) => n ?? "loading");
    const status = (e: unknown) => (e as { status?: number } | null)?.status;
    try {
      for (const sale of loadHeld(owner).filter((x) => !x.sent)) {
        try {
          await holdSale(heldBody(sale, profileId));
        } catch (e) {
          if (unreachable(e)) throw e;
          if (status(e) !== 409) continue;
        }
        const next = loadHeld(owner).map((x) => (x.key === sale.key ? { ...x, sent: true } : x));
        saveHeld(owner, next);
      }
      for (const key of loadGone(owner)) {
        try {
          await dropHeld(key);
        } catch (e) {
          if (unreachable(e)) throw e;
          if (status(e) !== 404) continue;
        }
        saveGone(owner, loadGone(owner).filter((k) => k !== key));
      }
      const { rows } = await heldSales(profileId);
      const server = rows.map((r) => fromServer(r, email)).filter((x): x is HeldSale => x !== null);
      const merged = mergeHeld(loadHeld(owner), server, loadGone(owner), rows.length < HELD_PAGE);
      saveHeld(owner, merged.device);
      setHeld(merged.device);
      setRemote(server);
      setHeldNote(null);
    } catch (e) {
      setHeldNote(unreachable(e) ? "away" : null);
      if (unreachable(e)) setRemote([]);
    } finally {
      syncing.current = false;
    }
  }, [owner, profileId, email]);
  useEffect(() => {
    void syncHeld();
    const timer = setInterval(() => void syncHeld(), 15_000);
    const back = () => void syncHeld();
    window.addEventListener("online", back);
    return () => {
      clearInterval(timer);
      window.removeEventListener("online", back);
    };
  }, [syncHeld]);
  const hold = () => {
    if (!lines.length) return;
    const sale = current();
    const next = putAside(held, sale, sale.at, sale.total);
    if (!saveHeld(owner, next)) return void toast(tr("This device could not keep the sale aside: its storage is full or blocked."), "error");
    setHeld(next);
    clearSale();
    toast(cardOn ? tr("Sale put on hold. The card's code is not kept: you will be asked for the card again when you resume it.") : tr("Sale put on hold"));
    focusScan();
    if (!(away || serverDown())) void push(sale);
  };
  // Takes a held sale off this device (deleting the register's copy first when it has one); the register's own rows come
  // onto the device first. Null when it was not taken, after saying why.
  const unhold = async (sale: HeldSale): Promise<HeldSale | null> => {
    const device = loadHeld(owner);
    const list = device.some((x) => x.key === sale.key) ? device : [sale, ...device];
    let took: Awaited<ReturnType<typeof takeHeld>>;
    try {
      took = await takeHeld(sale.key, list, loadGone(owner), { del: dropHeld, lost: unreachable, keepGone: (keys) => void saveGone(owner, keys) });
    } catch (e) {
      toast(errorMessage(e), "error");
      return null;
    }
    if (!took.taken) {
      if (saveHeld(owner, took.list)) setHeld(took.list);
      setRemote((r) => r.filter((x) => x.key !== sale.key));
      if (took.why === "elsewhere") toast(tr("This sale was already resumed or discarded on another till."), "error");
      return null;
    }
    setRemote((r) => r.filter((x) => x.key !== sale.key));
    if (!saveHeld(owner, took.list)) toast(tr("This device could not keep the sales on hold: its storage is full or blocked."), "error");
    setHeld(took.list);
    return took.sale ?? null;
  };
  const resume = async (key: string) => {
    const picked = shownHeld.find((s) => s.key === key);
    if (!picked) return;
    if (picked.erased) return void toast(tr("Its basket was erased: it can only be discarded."), "error");
    let aside: HeldSale | null = null;
    if (lines.length) {
      const ok = await confirmDialog({
        title: tr("Put the sale on screen on hold?"),
        message: (lines.length === 1 ? tr("It has {length} line. It will be held, and the one you picked brought back.", { length: lines.length }) : tr("It has {length} lines. It will be held, and the one you picked brought back.", { length: lines.length })),
        confirmLabel: tr("Hold it and resume"),
        cancelLabel: tr("Keep it"),
      });
      if (!ok) return;
      aside = current();
    }
    const sale = await unhold(picked);
    if (!sale) return;
    if (aside) {
      const next = putAside(loadHeld(owner), aside, aside.at, aside.total);
      if (!saveHeld(owner, next)) return void toast(tr("This device could not keep the sales on hold: its storage is full or blocked."), "error");
      setHeld(next);
      if (!(away || serverDown())) void push(aside);
    }
    setLines(sale.lines);
    // Another person's approvals were for their own session: they do not come back.
    setApprovals(sale.by ? [] : (sale.approvals ?? []));
    setVoided(sale.voided ?? []);
    setBuyer(sale.buyer ?? null);
    setCodes(sale.codes ?? []);
    setDiscount(sale.discount ?? "");
    setCards({});
    setCustomer(sale.customer);
    setSelected(sale.lines.at(-1)?.key ?? null);
    saleKey.current = sale.key;
    setDialog(null);
    if (sale.cardAgain) toast(cardAgain(), "error");
  };
  const discard = async (key: string) => {
    const sale = shownHeld.find((s) => s.key === key);
    if (!sale) return;
    const ok = await confirmDialog({ title: tr("Discard this held sale?"), message: (sale.lines.length === 1 ? tr("{length} line will be forgotten.", { length: sale.lines.length }) : tr("{length} lines will be forgotten.", { length: sale.lines.length })), confirmLabel: tr("Discard"), danger: true });
    if (!ok) return;
    await unhold(sale);
  };

  // ── selling ──
  const complete = async (tenders: Tender[], o: { invoiceNow: boolean; tip?: string }): Promise<string | null> => {
    if (noBuyer) return tr("Choose the customer first: this register has no customer of its own for a sale nobody is named on.");
    const at = new Date();
    // When it was sold, not when it reaches the server: on the clock its prices are for (the company's, else the workspace's),
    // which the server prices it again at. The sale has its own id, made when it began.
    const [day, hm] = momentIn(book?.time_zone, at).split(" ");
    const sale: Doc = {
      ...invoiceBody({ id: saleKey.current, profile: profileId, session: session.id, customer: customer.id, lines, tenders, approvals: approvals.map((a) => a.id), voided, invoiceNow: o.invoiceNow, cards, buyer, codes, discount, tip: o.tip }),
      posting_date: day,
      posting_time: `${hm}:${String(at.getUTCSeconds()).padStart(2, "0")}`,
    };
    const key = saleKey.current;
    const keep = (): string | null => {
      // An approval is checked by the server alone, and a card's code goes only to it: neither waits on the device.
      if (approvals.length) return tr("This sale carries another person's approval, which only the server can check and which lapses. Wait for the connection to sell it, or take away what was approved.");
      if (carriesCard(sale)) return tr("A card's code goes only to the server and is never kept on this device. This sale needs the connection.");
      // Sold without the server: when it arrives, the register's policy says what happens if it took more than the warehouse holds.
      // It names the snapshot it was priced with (when this device priced it) and the total it took payment for: the server prices it again
      // with exactly that snapshot, and a Price Difference is recorded for a person to look at when the totals do not agree.
      const queued: QueuedSale = { key, body: offlineSale(sale, { total: due, snapshot: calc.offline ? book?.version : undefined }), at: at.toISOString(), by: email, total: String(due) };
      // The sale is the device's only copy: if the device would not keep it, it stays on screen.
      if (!outbox.add(queued)) return tr("This device could not keep the sale: its storage is full or blocked. Connect to send it now, or free some space and try again.");
      const paid = tenders.map((t) => ({ kind: str(modes.find((m) => m.id === t.mode_of_payment)?.mode_type), amount: num(t.amount) }));
      // The change handed back is worked out on the total and the tip; the queued sale's own total stays the goods'.
      const change = tally(due + num(o.tip), paid, num(profile.write_off_limit), precision).change;
      // A receipt now, marked as not yet sent; the server numbers the sale when it arrives.
      setReceipt(keptReceipt(profile, calc.doc, sale, { customer: customer.title, due, change }));
      clearSale();
      setDialog(null);
      return null;
    };
    if (calc.offline || serverDown()) return keep();
    try {
      const done = await till<Doc>(docPath("PosInvoice"), { method: "POST", body: sale, query: { submit: true }, idempotencyKey: key });
      setReceipt(withMethodNames(profile, done));
      void qc.invalidateQueries({ queryKey: ["list", "PosInvoice"] });
      clearSale();
      setDialog(null);
      return null;
    } catch (err) {
      if (!unreachable(err)) return errorMessage(err);
      return keep();
    }
  };

  // The end of a shift is read from the server (what the register expects), so it waits for a connection.
  const shift = (to: string) => (away || serverDown() ? toast(tr("Closing the shift needs a connection: the register's figures are the server's."), "error") : navigate(to));
  const openReturns = () => {
    if (away || serverDown()) return void toast(tr("Returns need a connection: the sale being returned is read from the server."), "error");
    setDialog("returns");
  };

  // ── the keyboard ──
  const latest = useRef({ lines, selected, editing, ready, dialog: anyOpen });
  latest.current = { lines, selected, editing, ready, dialog: anyOpen };
  const act = useRef({ hold, openReturns, remove, changeQty });
  act.current = { hold, openReturns, remove, changeQty };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.altKey || e.ctrlKey || e.metaKey) return;
      const s = latest.current;
      const target = e.target as HTMLElement | null;
      const typing = !!target && (target.isContentEditable || /^(input|textarea|select)$/i.test(target.tagName));
      const open = s.dialog || !!document.querySelector("dialog[open]");
      if (open) return;
      const emptyScan = target === scan.current && !scan.current?.value;
      const go = (fn: () => void) => {
        e.preventDefault();
        fn();
      };
      switch (e.key) {
        case "F2":
          return go(() => scan.current?.focus());
        case "F3":
          return go(() => s.selected && setEditing((c) => (c === s.selected ? null : s.selected)));
        case "F4":
          return go(() => s.ready && setDialog("pay"));
        case "F9":
          return go(() => act.current.hold());
        case "F10":
          return go(() => setDialog("held"));
        case "F8":
          return go(() => act.current.openReturns());
        case "Escape":
          return go(() => {
            setEditing(null);
            scan.current?.focus();
          });
      }
      if (emptyScan || !typing) {
        const at = s.lines.findIndex((l) => l.key === s.selected);
        const line = s.lines[at];
        if (e.key === "ArrowDown" && s.lines.length) return go(() => setSelected(s.lines[Math.min(at + 1, s.lines.length - 1)]?.key ?? s.lines[0].key));
        if (e.key === "ArrowUp" && s.lines.length) return go(() => setSelected(s.lines[Math.max(at - 1, 0)].key));
        if (line && e.key === "Delete") return go(() => act.current.remove(line.key));
        if (line && e.key === "+") return go(() => act.current.changeQty(line.key, line.qty + 1));
        if (line && e.key === "-") return go(() => line.qty > 1 && act.current.changeQty(line.key, line.qty - 1));
      }
      // A scanner types wherever focus was: send it to the scan box, and the code goes in.
      if (!typing && e.key.length === 1 && e.key !== " ") scan.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const pending = outbox.queued.filter(outbox.mine).length;
  const view = (
    <div className="pos">
      <header className="pos-head">
        <Store className="size-5 text-muted-foreground" aria-hidden="true" />
        <h1>{isolate(str(profile.profile_name))}</h1>
        <Badge>{session.number ? tr("Session {number}", { number: session.number }) : tr("Session open")}</Badge>
        {serving && <Badge tone="blue">{tr("Serving: {who}", { who: serving })}</Badge>}
        {away ? (
          <Badge tone="amber" title={tr("Selling from this device; sales are sent when the connection is back")}>
            <CloudOff className="size-3.5" aria-hidden="true" /> {tr("Offline")}
          </Badge>
        ) : (
          pending > 0 && (
            <Badge tone="amber">
              <WifiOff className="size-3.5" aria-hidden="true" /> {tr("{pending} to send", { pending })}
            </Badge>
          )
        )}
        <span className="spacer" />
        <Button className="pos-btn" onClick={() => setDialog("held")}>
          {tr("On hold")}
          {shownHeld.length > 0 && <Badge tone="blue">{shownHeld.length}</Badge>}
        </Button>
        <Button className="pos-btn" onClick={openReturns} title={away ? tr("Returns need a connection") : undefined}>
          {tr("Return")}
        </Button>
        <Menu label={tr("Shift")} buttonClass="btn btn-default btn-md pos-btn">
          {(close) => (
            <>
              <MenuItem onSelect={() => (close(), shift("/shift"))}>{tr("Count the drawer and close the shift")}</MenuItem>
              <MenuItem onSelect={() => (close(), shift("/shift#cash"))}>{tr("Cash in or out")}</MenuItem>
              {clockItems(clocking.data === true, !(away || serverDown())).map((c) => (
                <MenuItem key={c.kind} refusal={c.refusal} onSelect={() => (close(), void press(c.kind))}>
                  {c.label}
                </MenuItem>
              ))}
              {manager && <MenuItem onSelect={() => (close(), shift("/differences"))}>{tr("Price differences")}</MenuItem>}
              <MenuItem onSelect={() => (close(), setDialog("pin"))}>{tr("Set my PIN")}</MenuItem>
              <MenuItem onSelect={() => (close(), setDialog("devices"))}>{tr("Devices")}</MenuItem>
              <MenuItem onSelect={() => (close(), shift("/doubt"))}>{tr("Receipts in doubt")}</MenuItem>
              {onSwitch && (
                <MenuItem
                  onSelect={() => {
                    close();
                    onSwitch();
                  }}
                >
                  {tr("Switch register")}
                </MenuItem>
              )}
            </>
          )}
        </Menu>
        <Button className="pos-btn" onClick={lock} title={tr("Lock the till; whoever serves next unlocks it with their PIN")}>
          <Lock className="size-4" aria-hidden="true" /> {tr("Lock")}
        </Button>
        <Button className="pos-btn" aria-label={tr("Keyboard shortcuts")} title={tr("Keyboard shortcuts")} onClick={() => setDialog("keys")}>
          ?
        </Button>
      </header>

      <section className="pos-items" aria-label={tr("Items")}>
        <form onSubmit={onScan} className="pos-scan">
          <div className="pos-scan-box">
            <ScanBarcode className="pos-scan-icon" aria-hidden="true" />
            <input
              ref={scan}
              className="input"
              autoFocus={fine()}
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder={tr("Scan a barcode or search items")}
              aria-label={tr("Scan a barcode or search items")}
              aria-keyshortcuts="F2"
            />
          </div>
          <Button type="submit" className="pos-btn">
            {tr("Add")}
          </Button>
          <Button className="pos-btn" aria-label={tr("Scan with the camera")} title={tr("Scan with the camera")} onClick={() => void cameraPress(shellScan(), () => setDialog("camera"), (code) => void scanText(code))}>
            <Camera className="size-4" aria-hidden="true" />
          </Button>
          {scale && (
            <Button className="pos-btn" loading={weighing} disabled={!selected} title={tr("Weigh the selected line on the scale")} onClick={() => void weigh()}>
              <Scale className="size-4" aria-hidden="true" /> {tr("Weigh")}
            </Button>
          )}
        </form>
        {clockNote && (
          <Alert tone={clockNote.tone}>
            {isolate(clockNote.text)}
            {clockNote.place && (
              <Button className="pos-btn" onClick={() => void sendPlace(clockNote.place!)}>
                {tr("Send this device's position")}
              </Button>
            )}
          </Alert>
        )}
        {outbox.queued.length > 0 && <OutboxBar queued={outbox.queued} mine={outbox.mine} signedOut={outbox.signedOut} onSend={() => void outbox.flush()} onRetry={outbox.retry} onDiscard={outbox.discard} />}
        {tabs.length > 1 && (
          <Tabs
            id="pos-groups"
            tabs={[{ id: ALL, label: tr("All") }, ...tabs.map((g) => ({ id: g.id, label: g.group_name }))]}
            value={picked?.id ?? ALL}
            onChange={(id) => {
              setTab(id === ALL ? null : id);
              // A click or a touch hands the focus back to the scan box; the arrow keys keep it on the tab (the kit moves it there).
              focusScan();
            }}
          />
        )}
        <GroupPanel tab={tabs.length > 1 ? (picked?.id ?? ALL) : null}>
        {items.error ? (
          <Problem error={items.error} onRetry={() => void items.refetch()} />
        ) : (
          <ul className="pos-tiles">
            {items.isLoading && Array.from({ length: 8 }, (_, i) => <li key={i} className="pos-tile skeleton" aria-hidden="true" />)}
            {tilesOf(items.data?.rows ?? [], book).map((tile) =>
              "item" in tile ? (
                <li key={str(tile.item.id)}>
                  <button type="button" className="pos-tile" onClick={() => add({ id: str(tile.item.id), name: str(tile.item.item_name) || str(tile.item.item_code) })}>
                    <span className="pos-tile-name">{str(tile.item.item_name) || str(tile.item.item_code)}</span>
                    <span className="pos-tile-meta">
                      <span className="faint">{isolate(str(tile.item.item_code))}</span>
                      {listed.has(str(tile.item.id)) && <strong>{isolate(money(listed.get(str(tile.item.id))?.list))}</strong>}
                    </span>
                  </button>
                </li>
              ) : (
                // A template: its variants are chosen in a dialog; the template itself is never sold.
                <li key={`template:${tile.group}`}>
                  <button
                    type="button"
                    className="pos-tile"
                    aria-haspopup="dialog"
                    onClick={() => {
                      setChoosing({ template: tile.group, name: tile.name });
                      setDialog("variant");
                    }}
                  >
                    <span className="pos-tile-name">{isolate(tile.name)}</span>
                    <span className="pos-tile-meta">
                      <span className="faint">{tr("{n} choices", { n: tile.count })}</span>
                    </span>
                  </button>
                </li>
              ),
            )}
          </ul>
        )}
        {items.data && !items.data.rows.length && (
          <StatePanel
            kind={q ? "no-matches" : "empty"}
            title={q ? tr("No items match “{q}”.", { q }) : picked ? tr("No items in {group}.", { group: picked.group_name }) : tr("No items to show.")}
            onClear={q ? () => setSearch("") : undefined}
            clearLabel={tr("Clear the search")}
          />
        )}
        </GroupPanel>
      </section>

      <section className="pos-sale" aria-label={tr("Sale")}>
        <LinkInput to="Customer" value={customer.id} title={customer.title} onChange={(id, title) => setCustomer({ id, title })} label={tr("Customer")} placeholder={hasWalkIn ? titleOf(profile, "customer") || tr("Walk-in customer") : tr("Choose a customer")} required={!hasWalkIn} />
        {lines.length === 0 ? (
          <p className="pos-empty">{tr("Scan or tap items to start a sale.")}</p>
        ) : (
          <CartLines
            lines={lines}
            priced={priced}
            pending={calc.pending}
            selected={selected}
            editing={editing}
            limits={limits}
            approvals={approvals}
            profile={profile}
            cards={cards}
            away={away || serverDown()}
            baseOf={baseOf}
            onSelect={setSelected}
            onEdit={setEditing}
            onQty={changeQty}
            onChange={(key, patch) => setLines((l) => adjustLine(l, key, patch))}
            onAsk={(asks, apply) => asker.ask({ title: tr("Approval for this line"), sale: saleKey.current, steps: asks, done: (got) => (setApprovals((a) => [...a, ...got]), apply()) })}
            onCard={(key, code, pin) => setCards((c) => ({ ...c, [key]: { code, ...(pin ? { pin } : {}) } }))}
            onRemove={remove}
          />
        )}
        {lines.length > 0 && <SaleDiscount value={discount} limit={limits.discount_percent} disabled={dialog !== null} onApply={applyDiscount} onDone={focusScan} />}
        {calc.error && (
          <p role="alert" className="pos-error">
            {isolate(calc.error)}
          </p>
        )}
        {saleAsks.length > 0 && (
          <Button className="pos-btn" disabled={away || serverDown()} onClick={() => asker.ask({ title: tr("Approval for this sale"), sale: saleKey.current, steps: saleAsks, done: (got) => setApprovals((a) => [...a, ...got]) })}>
            {tr("Ask for approval")}
          </Button>
        )}
        {noCard && <p className="muted">{tr("Scan or type the card's code for {item_name}: open the line.", { item_name: noCard.item_name })}</p>}
        {calc.pending && lines.length > 0 && !calc.doc && (
          <p className="muted">
            <Spinner small /> {tr("Pricing…")}
          </p>
        )}
        {calc.doc && lines.length > 0 && <Totals doc={calc.doc} due={due} offline={calc.offline} builtAt={book?.built_at} version={book?.version} />}
        <div className="pos-actions">
          <Button className="pos-btn" disabled={!lines.length} onClick={hold} aria-keyshortcuts="F9">
            {tr("Hold")}
          </Button>
          <Button className="pos-btn" disabled={!lines.length} onClick={clearSale}>
            {tr("Clear")}
          </Button>
          <Button variant="primary" className="pos-btn pos-pay" disabled={!ready} onClick={() => setDialog("pay")} aria-keyshortcuts="F4">
            {calc.pending && lines.length ? tr("Pricing…") : ready ? tr("Pay {due}", { due: money(due) }) : tr("Pay")}
          </Button>
        </div>
      </section>

      {lines.length > 0 && (
        // Phones: the sale panel is below the items, so the total and Pay stay in reach.
        <div className="pos-bar">
          <span>
            {lines.length} {lines.length === 1 ? tr("line") : tr("lines")}
            {ready && <strong>{isolate(money(due))}</strong>}
          </span>
          <Button variant="primary" className="pos-btn" disabled={!ready} onClick={() => setDialog("pay")}>
            {calc.pending ? tr("Pricing…") : tr("Pay")}
          </Button>
        </div>
      )}

      {dialog === "pay" && (
        <PayDialog
          profile={profile}
          modes={modes}
          due={due}
          grand={grand}
          walkIn={walkIn}
          noBuyer={noBuyer}
          customerTitle={customer.title}
          onCustomer={(id, title) => setCustomer({ id, title })}
          customer={found ?? customer.id}
          program={str(calc.doc?.loyalty_program) || null}
          offline={away || serverDown()}
          steps={steps}
          buyer={buyer}
          onBuyer={setBuyer}
          codes={codes}
          onCodes={setCodes}
          doc={calc.doc}
          problem={calc.error ?? null}
          pricing={calc.pending}
          namedAbove={book?.buyer?.named_above ?? null}
          onClose={() => setDialog(null)}
          onComplete={complete}
        />
      )}
      {dialog === "held" && <HeldDialog held={shownHeld} note={heldNote} onResume={(k) => void resume(k)} onDiscard={(k) => void discard(k)} onClose={() => setDialog(null)} />}
      {dialog === "keys" && <KeysDialog onClose={() => setDialog(null)} />}
      {dialog === "variant" && choosing && book && (
        <VariantDialog
          book={book}
          template={choosing.template}
          name={choosing.name}
          onChoose={(v) => {
            add({ id: v.id, name: v.name || v.code });
            setDialog(null);
          }}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "returns" && (
        <Guard
          onError={() => {
            toast(tr("Returns could not be loaded. Check the connection and try again."), "error");
            setDialog(null);
          }}
        >
          <Suspense fallback={<ReturnsLoading onClose={() => setDialog(null)} />}>
            <ReturnDesk
              profile={profile}
              session={session.id}
              modes={modes}
              limits={limits}
              reasons={reasons}
              onClose={() => setDialog(null)}
              onDone={(done) => {
                setDialog(null);
                setReceipt(done);
              }}
            />
          </Suspense>
        </Guard>
      )}
      {dialog === "pin" && <SetPinDialog profile={profileId} offline={away || serverDown()} onClose={() => setDialog(null)} />}
      {dialog === "camera" && (
        <Suspense fallback={<ReturnsLoading title={tr("Scan with the camera")} onClose={() => setDialog(null)} />}>
          <CameraDialog
            onClose={() => setDialog(null)}
            onCode={(code) => {
              setDialog(null);
              void scanText(code);
            }}
          />
        </Suspense>
      )}
      {dialog === "devices" && (
        <Suspense fallback={<ReturnsLoading title={tr("Devices of this register")} onClose={() => setDialog(null)} />}>
          <DevicesDialog profile={profileId} session={session.id} limits={limits} reasons={reasons} offline={away || serverDown()} onClose={() => setDialog(null)} />
        </Suspense>
      )}
      {asker.node}
      {receipt && <ReceiptDialog profile={profile} session={session.id} sale={receipt} limits={limits} reasons={reasons} offline={away || serverDown()} onClose={() => setReceipt(null)} />}
    </div>
  );
  if (locked) {
    return (
      <div className="pos-away">
        <div className="pos-head">
          <Store className="size-5 text-muted-foreground" aria-hidden="true" />
          <h1>{isolate(str(profile.profile_name))}</h1>
          <Badge>{session.number ? tr("Session {number}", { number: session.number }) : tr("Session open")}</Badge>
          {away && (
            <Badge tone="amber">
              <CloudOff className="size-3.5" aria-hidden="true" /> {tr("Offline")}
            </Badge>
          )}
        </div>
        <LockScreen
          session={session.id}
          cashier={email}
          serving={serving}
          people={peopleOf(profile, email)}
          anyone={!((profile.users as Doc[] | undefined) ?? []).length}
          offline={away || serverDown()}
          onUnlock={unlock}
        />
      </div>
    );
  }
  return <Currency.Provider value={{ precision, code }}>{view}</Currency.Provider>;
}

function OutboxBar({
  queued,
  mine,
  signedOut,
  onSend,
  onRetry,
  onDiscard,
}: {
  queued: QueuedSale[];
  mine: (s: QueuedSale) => boolean;
  signedOut: boolean;
  onSend: () => void;
  onRetry: (k: string) => void;
  onDiscard: (k: string) => void;
}) {
  const money = useMoney();
  const refused = queued.filter((s) => s.error && mine(s));
  const others = queued.filter((s) => !mine(s));
  const own = queued.length - others.length;
  return (
    <div role="status" className="pos-outbox">
      {own > 0 && (
        <div className="pos-outbox-row">
          <SaveStatus state="local" />
          <span className="pos-outbox-text">
            {(own === 1 ? (signedOut ? tr("1 sale is kept on this device until you sign in again") : tr("1 sale is kept on this device until they can be sent")) : (signedOut ? tr("{own} sales are kept on this device until you sign in again", { own }) : tr("{own} sales are kept on this device until they can be sent", { own })))}.
          </span>
          {signedOut ? (
            <Button onClick={() => shell().session.reauthenticate()}>{tr("Sign in to send")}</Button>
          ) : (
            <Button onClick={onSend}>{tr("Send now")}</Button>
          )}
        </div>
      )}
      {others.length > 0 && (
        <p className="pos-outbox-row">
          {placed(tr("{p1} by {value} will be sent when they sign in on this device."), { p1: others.length === 1 ? tr("1 sale") : tr("{length} sales", { length: others.length }), value: [...new Set(others.map((s) => s.by))].join(", ") })}
        </p>
      )}
      {refused.map((s) => (
        <div key={s.key} className="pos-outbox-row">
          <span className="pos-outbox-text">
            {tr("Sale of")} {isolate(formatMoment(s.at, { timeStyle: "medium" }))}
            {s.total ? ` (${money(s.total)})` : ""} {tr("was refused: {error}", { error: s.error ?? "" })}
          </span>
          <Button onClick={() => onRetry(s.key)}>{tr("Retry")}</Button>
          <Button variant="ghost" onClick={() => onDiscard(s.key)}>
            {tr("Discard")}
          </Button>
        </div>
      ))}
    </div>
  );
}
