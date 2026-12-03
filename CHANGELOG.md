# Changelog

## 0.25.0

Needs ERP's `accounting` 0.4.4 (its ledger operations `post_entry` with `merge`, `reverse_entries` with `as_original`,
`allocate`, `unallocate`); the clock needs HR's `hr` 0.14.1 and the connector with HR installed. Packages `pos` 0.1.5 and
the new `pos_hr` 0.1.0. No database change: the connector adds an action, no table.

- **Clock in and out at the till** (POS-CLOCK): the connector with HR (`connectors/hr`, package `pos_hr` 0.1.0) gives a
  register the action `clock`; the Shift menu's Clock in and Clock out record the cashier's own check-in in HR
  (`hr.employee_checkin.create`), made at the register, once per press. HR's refusals are shown in its words; one asking
  for a place offers this device's position.
- **Ledger postings and invoice settlement go through ERP's operations** (pos-interapp): cash movements, a sale's cost
  of goods, a closing's entries per day, their reversals and the closing's settlement of its invoices call
  `accounting.company.post_entry`, `reverse_entries`, `allocate` and `unallocate` (`^0.4.4`) with Point of Sale's
  granted use; ERP merges and rounds the lines as before. Package `pos` 0.1.5. Stock, pricing, promotions and
  localization stay on ERP's crate.
- **The shell's scanner** (S13-A5): where the app's shell can scan (the native app), the till's camera button uses it;
  elsewhere, or when it fails, the till's own camera dialog, as before.

## 0.24.0

Package `pos` 0.1.4. Database: new nullable fields (`PosDevice.gateway_device`, `print_operation`); the schema sync adds
them.

- **A receipt printer behind an IoT Edge gateway** (S14-10): a register's printer can be reached through a gateway
  (route Gateway, the ops Device and its print operation). The till's bytes go as one command of the platform's ledger
  under the original's key (`PosReceiptEvent.send_to_gateway`); what the ledger hears back settles the original
  (printed, not sent or unknown), and only the ledger says it never left. Any browser prints through it, no pairing.

## 0.23.0

Needs the platform with dashboards (Studio, S8). The app now ships a dashboard, "Stores": number cards for sales, sales count and returns today, and charts of sales by store and register, by payment method and by hour, with store, register and period filters. It is shared with POS Manager; each person sees only the figures of what they may read. Package `pos` 0.1.3. No database change.

## 0.22.1

The app now says what an agent's calls are (AG-4). A sale's grand total is declared as money (on submit, void and exchange; submitting a sale is marked as leaving the installation); cash movements and their totals are money too. Voiding a sale is destructive. Taking over and handing back a till, opening the drawer, sending a receipt, setting a PIN, resolving a stock shortfall, settling, reviewing a price difference, and changes to profiles, devices, limits, return policy, loyalty and approvals stay a person's decision. The tables `pos_staff_pin` and `pos_snapshot` are listed as plain. Package `pos` 0.1.2. No code or database change.

## 0.22.0

Database: one new nullable field (`PosInvoiceItem.weight_source`, package `pos` 0.1.1); the schema sync adds it. Gate
receipts of `approve` and `take_over` no longer keep the person's address.

- **The till prints to the register's printer** (S16): a receipt printer paired on this computer (Shift, Devices: USB or
  serial, Chrome or Edge) gets the original, encoded in the till from the register's lines (ESC/POS, a code page per
  line, a line in a script no code page holds drawn as an image), with the drawer's kick when the register says the
  sale opens it. What came out is said to the register: nothing sent gives the original back for the next press; a
  print that broke off asks the cashier whether it came out. **Receipts in doubt** (Shift) lists originals nobody
  settled. Devices also has a test page and the drawer with no sale (a reason, and an approval beyond the cashier's
  limits). A sale made offline and paid in cash records its drawer's opening as it arrives.
- **Customer display**: a window for a second screen that follows the till: lines, total, change, thank you.
- **Camera scan**: the browser's barcode detector where it has one, else zxing-wasm, loaded on the press.
- **Scale**: a paired serial scale weighs the selected line; a line says whether its weight was read or typed.
- **No address in a kept receipt**: `approve` answers the approver's address, and `take_over` the operator's, in the
  first answer only (`answer_once`); a repeat is told so.

## 0.21.1

A fault fixed (Sharing K0-7); no database change. Builds against Ferrum with K0-1 (one read path, `reports::readable_*`).

- **Reports read only what their caller may.** Daily Sales grouped by Item Group, and the item lookup browsing a group,
  are refused for someone who may not read an item's group (a role's rule can hide it); their totals per group would
  tell the groups. For them Daily Sales groups by item, as by default, and its Item Group column and values are left
  out, as is the group in the lookup's rows.

## 0.21.0

Database: two new entities (`PosDevice`, `PosDrawerEvent`) and new nullable fields (`PosReceiptEvent.state`, `device`,
`settled_by`; `PosProfile.fiscal_operation`; `PosInvoice.fiscal`); the schema sync adds them, nothing moves. A cashier now
reads their own receipt events. The till's interface is unchanged.

- **A register's devices** (S16, the server half): receipt printers with the cash drawer each opens, scales, customer
  displays, and how the till reaches each (USB or serial from the browser, a second screen); a printer is never on a
  second screen and only a printer opens a drawer. Through an IoT Edge gateway comes when the gateway takes a receipt's
  bytes.
- **The original to one printer.** `print_receipt` takes the register's printer (`device`): the original is issued to it
  once, under the sale's lock, and stays Issued until the till says what came out with `settle` of the event (printed;
  unknown until a person says; not sent or not printed gives the sale its original back, under the same lock). The
  cashier who issued it or a manager settles it, once. Without a printer it is printed through the browser's dialog, as
  before. The printer's lines are `GET /paper/{event}?format=text`, from the new text template `pos.receipt_text`.
- **The cash drawer recorded.** A sale paid in cash whose original goes to a printer with a drawer opens it once
  (`Drawer Opened`, kind Sale); a print that never left takes that record back. `open_drawer` of the session (No Sale)
  takes one of the business's reasons and the right to it (Open Drawer in the role's limits, narrowed while someone else
  serves) or another person's approval for No Sale, used once.
- **A fiscal device's seam.** A register may name an operation a country's add-on offers (`fiscal_operation`): each sale
  is queued for it once after it is made (job `pos.fiscalise`, key the sale), its answer is kept on the sale
  (`fiscal`), the receipt waits for it and prints its text and QR, and a device that printed the receipt itself marks
  the original printed.

## 0.20.0

The till only: no server, database or package change. The till's interface is rebuilt.

- **The till's lock screen** (POS-12, the till). Lock, in the till's header, hides the sale (it is kept) and asks who
  serves next: the session's cashier first, then the register's Allowed Users, or anyone who works the tills by their
  email when the register names nobody. With their PIN the person serves from now (`take_over`); the cashier unlocks
  with their own PIN (`hand_back`). The PIN is sent in its one request and dropped; a wrong PIN, a lockout and someone
  who does not work this till are said plainly. The header says "Serving: …" while someone else serves, and the till's
  limits are read again, so it holds the sale to the narrower limits the server holds it to. A reload keeps the till
  locked. Offline nothing switches: the lock screen says so and the till carries on as whoever serves.

## 0.19.0

Database: four new nullable fields (`PosOpeningEntry.operator`, `operator_since`, `operator_limits`,
`PosInvoice.served_by`); the schema sync adds the columns, nothing moves. The till's interface is unchanged.

- **Someone else serving at a cashier's till by their PIN** (POS-12, the server). The till stays signed in as the
  cashier whose session is open, who answers for the drawer. Two operations of the open session: `take_over`
  (`operator`, `pin`): the person, proved by their PIN with the same wrong-PIN count and lockout as an approval,
  allowed at the register and holding the Cashier or POS Manager role, serves from now; the session names them, when,
  and what they may do there. `hand_back` (`pin`): the cashier's own PIN, since it gives the cashier's rights back. Only
  the session's cashier hands its till over, never to themselves.
- A sale made online records who served it (`served_by`, set by the server; what a till sends for it is ignored) and is
  held to the narrower of the two people's limits (`Limits::narrower`), as are voids, reprints and receipts sent from
  that till, and `GET /limits`. A sale made offline is the cashier's own: nothing switches offline.
- The person serving cannot approve their own acts.
- Both are kept with the records when a person's data is erased (`personal_data`, retained with a reason).

## 0.18.0

The snapshot gains `variant_of` and `templates`; no database change. The till's interface is rebuilt.

- **A template's variants as one tile.** Where ERP's Stock Operations add-on is installed, the register's snapshot
  says for each item the template it is a variant of (`variant_of`, read from the add-on's `stk_variant_of` as the
  cashier; null without the add-on) and names those templates once (`templates`, `[]` without). The till draws one
  tile per template with "{n} choices", in the first variant's place, and drops the template's own tile; tapping it
  opens "Choose one of {name}", every variant of it in the price book by name (the template's name taken off the
  front), with its code and its price. The first has the focus, Up and Down move, Enter chooses, Escape closes; the
  chosen variant goes on the sale as any item, and the focus goes back to the scan box. The same online and offline,
  since the grouping comes from the price book; a device without one, or a template with one variant listed, shows
  plain tiles. Scanning a variant's barcode adds it as before. The pricing engine is not given the templates.
  Choosing by size and colour buttons waits for ERP to offer each variant's attribute values.
- Every register's snapshot version changes once, as its content does.

## 0.17.0

The till only: no server, database or package change. The till's interface is rebuilt.

- **Item groups as tabs above the tiles.** "All" first, then the register's Item Groups Shown, or else the groups one
  level under the top of the group tree (the top ones when it is flat); fewer than two, no tabs. A tab shows its group's
  items and its sub-groups', cut to what the register shows, online (the item list asks for those groups) and offline
  (the price book is searched inside them); typing searches inside the picked tab, and a scanned code sells any item. The
  groups are read once with the ordinary list (a cashier may read them) and remembered with the register for offline; a
  memory kept before this release has none until the till has been online once. Built on the kit's tabs: arrows (right
  to left too), Home and End; a click or a touch hands the focus back to the scan box. A tab with no items says so by
  name. Pictures on tiles wait for a picture field on items.

## 0.16.0

The till only: no server, database or package change. The till's interface is rebuilt.

- **Tips at the till.** At a register that names a Tips Account the pay window has a "Tip" field under "Total due"
  (not on a return). A tip shows "To pay" with the total and the tip; cash, change, what is still due and the quick cash
  amounts are worked out on both, while points and a card's stored value still pay the goods only. Paid with points,
  on account or with stored value beyond the goods, it says "A tip is paid in cash or by card." and the sale cannot be
  completed, as the server would refuse it. The sale is sent with `tip_amount`, online or from the outbox, and a queued
  sale's `till_total` stays the goods' total. The receipt window and the device's own receipt show the tip.

## 0.15.0

Database: four new nullable fields (`PosProfile.tip_account`, `PosInvoice.tip_amount` and `tip_account`, `PosClosingEntry.tips`).
An existing workspace names no Tips Account, so nothing changes until it sets one. Server and papers only; the till's tip
entry follows.

- **Tips.** A register that names a Tips Account takes a tip on a sale (`tip_amount`): settled with the sale's tenders
  against the total plus the tip (change and write-off included), paid in money only ("a tip is paid in cash or by card"),
  refused on a return and where the register names no account. The account is fixed on the sale when it is submitted.
- **Owed, never income.** The tip is outside every total, so it is not taxed, earns no points and is not invoiced. The
  closing debits the tenders as before and credits the tip to the account the sale fixed, settling the consolidated
  invoice for what paid for the goods only; a cancelled closing takes it back with the rest; a voided sale books none.
  `PosClosingEntry.tips` sums the shift's tips (blanked while a blind count is open).
- **A return never refunds the tip.** What a sale can give back in money is what paid for the goods: the tip comes off
  its money tenders (`logic::net_of_tip`), so points never come back as cash through a tip.
- The receipt shows the tip under the total, and the shift report the shift's tips.

## 0.14.0

Database: one new entity, `PosHeldSale` (an existing workspace gets an empty table; each device sends its held sales on its
first pass). Needs the same platform and ERP as 0.13.0. The till's interface is rebuilt.

- **Held sales are kept by the server too.** A held sale is a record (`pos.pos_held_sale.create`, `.list`, `.delete`, the
  entity's own operations): the cashier who held it sees it on their other tills, a POS Manager sees everyone's, and an
  agent does the same. `cashier` is always the caller; the register must admit them; the basket is 1 to 500 lines of an
  item and a quantity, at most 256 KB, and never holds a card's code or PIN. An erasure by customer blanks the basket and
  the name on it.
- **The device stays the first copy.** Holding saves on the device, then sends the record under `held:{key}`; offline it
  waits and goes with the next pass (on opening, when the connection comes back, every 15 seconds). Resuming or
  discarding one the register has deletes it there first, so only one till takes it: another till that already did is
  said plainly. A delete whose answer is lost resumes from the device's copy and is sent again later. A sale another
  person held comes back without their approvals.
- The list says who held a sale, which the register does not have yet, and when only this device's are shown.

## 0.13.0

The till only: no server, database or package change. The till's interface is rebuilt.

- **A discount on the whole sale at the till.** "Discount on the sale (%)" under the lines, with the cashier's own limit as
  its hint, applied when the field is left or Enter is pressed. It counts with the lines' discounts against the limits
  as the server counts them; past them, another person's PIN approves it first (cancelled, the field goes back). The sale
  is sent with `discount_percent` (only above zero), online or from the outbox, and the till prices it offline with the
  same engine, so the server finds no difference when it prices the sale again. A held sale and a reloaded page keep it.
- Three tests pin what the till relies on: a discount within the limit, one past it with an approval, and an offline sale
  with one that the server prices the same.

## 0.12.0

No database change: `PosReceiptEvent.kind` takes `Original` too, four actions are added, metadata only. Needs the same
platform and ERP as 0.11.0. The till's interface is rebuilt.

- **Receipts are operations of the cashier's own open session.** `pos.pos_opening_entry.print_receipt` (the sale's first
  receipt, once: an event of kind `Original` now says who printed it), `.reprint` (a copy, counted, or a gift receipt, by
  someone who may reprint or with an approval for that sale in that session, used once) and `.send_receipt` (by message,
  with the buyer's consent; the address is a secret parameter, so it stays out of the audit entry and the receipt). Each
  answers its event; the page is `GET /api/app/pos/paper/{event}`, for the person who asked or someone who may read the
  event. A colleague who may reprint still gives a copy of another cashier's sale, from their own session.
- **An exchange is the action of the return's draft.** `pos.pos_invoice.exchange` takes the sale going out's draft, carries
  what came back to it through the Exchange Clearing method and submits both, or neither. The same exchange sent again
  under its key is answered with what was made; until now it was refused.
- **The register's own routes only read.** The first receipt's `GET /receipt/{sale}`, `POST /reprint`, `POST /send` and
  `POST /exchange` are gone; the snapshot's cache of the versions it gave out is the one thing the site still keeps.
- The till prints a receipt from the event's page (a second press fetches the same page), sends with one key per address
  and consent until it goes through, and makes an exchange in four steps that each repeat safely; a refused exchange
  takes its two drafts back and says "That did not go through, and nothing was exchanged."

## 0.11.0

No database change: two actions and three contracts in the package, metadata only. Needs the same platform and ERP as
0.10.0. The till's interface is rebuilt.

- **Setting a PIN and approving by one are operations.** `pos.pos_profile.set_pin` (a register's action: the caller
  sets their own PIN; read on the register is enough) and `pos.pos_opening_entry.approve` (an action of the cashier's
  open session: another person's PIN approves one act on one sale) are in the catalog with contracts, go through the
  gate and are audited, so an agent or an API client asks them exactly as the till does. The PIN is their secret
  parameter: the platform keeps it out of the audit entry, the receipt and error texts. The register's own routes no
  longer take either; the till calls the actions, with a new key for each press.
- **An approval is asked in one's own session.** Another cashier does not find the session, and a manager, who may
  write it, is refused; a closed session refuses it in its own words before any PIN is checked. A wrong PIN is still
  counted whatever becomes of the action and leaves no approval and no receipt, so the same key may try again; the same
  key with the same request is answered with the approval already made.
- **`void`, `resolve` and `review` say what "done" means** and that they answer the record's new status.

## 0.10.0

No database or interface change. Needs Ferrum 0.4.0 (apps' upkeep runs one workspace at a time, on whichever replica is free).

- **Upkeep is one workspace's.** `maintenance(k, tenant)` expires that workspace's loyalty points and forgets that
  workspace's old price snapshots (`pos_snapshot` rows of `tenant_id`); it no longer lists workspaces or deletes across them.

## 0.9.5

Needs ERP 0.32.0 or later and the same platform as 0.9.4. No interface or database change.

- **Builds against ERP 0.32.0.** ERP's `ledger::reversal_point` takes the context instead of the tenant id; the closing, the invoice and the session pass it. No figure in a test changed.

## 0.9.4

Needs ERP 0.31.0 or later and the same platform as 0.9.3. No interface or database change.

- **Builds against ERP 0.31.0.** ERP's ledger takes the kernel to settle an invoice and to take a settlement back, and
  keeps the invoice's outstanding amount and status in step itself, when a closing settles its invoices and when a
  cancelled closing takes the settlement back. The closing passes the kernel and no longer brings the invoice in
  step itself after settling it.
- The tests make the company's fiscal year before the current one: ERP refuses a posting on a day no accounting
  period holds, and the month-end shift and the sales dated a month back fall in that year during a year's first
  month. The month-end test closes the month through the company's own year rather than a year of its own.

## 0.9.3

Server only. Needs the same platform and ERP as 0.9.2. No interface or database change.

- **A closing books each day's sales on that day.** The consolidated sales invoices and credit notes were all dated on
  the closing's day, and one journal entry settled them there, while each sale's stock had left on the day it was
  sold: a session that ran past midnight at a month's or tax period's end, or was closed days later, put the earlier
  day's revenue and output tax in the later period, and a sale whose month had been closed since still reached the
  books, in the open month. Sales and returns are now consolidated per customer and day of sale (and original
  invoice), each invoice dated on its day and settled on it, one journal entry per day of sale; a closing whose sales
  fall in a closed period is refused, as their stock would be. What the count found missing or extra is booked on
  the closing's day, as before.
- **The register's dates and times are the workspace's.** The day a till's own date may run ahead of was the UTC day;
  a sale the till did not time took the UTC time of day beside the workspace's date (and was priced, and its stock
  ordered, at that time); and the lowest price a return without a receipt is priced at, the points that expire and
  the price the item lookup shows were all read against the database's day, which is UTC. All are on the workspace's
  day and clock now, so a shop east or west of UTC no longer meets yesterday's or tomorrow's rules around midnight.

## 0.9.2

Needs ERP 0.30.4 or later (`stored_value::typed`) and the same platform as 0.9.1. No interface change.

- **A gift card sold at the till, or store credit refunded onto a new card, opens again.** Against ERP 0.27.0 and
  later the sale was refused when it was submitted ("the code typed for ••••0001: is no longer kept: type it again"):
  the till kept the new card's code as its hash and the PIN's hash and wrote them onto ERP's invoice line and refund
  by SQL, in a form ERP no longer reads. The till now asks ERP to keep the code when the sale is saved and keeps only
  ERP's one-time handle and the last four characters, which it passes on with the invoice line or the refund; the
  PIN's hash is no longer on the till's line. A draft whose code is typed again, whose line is taken off or which is
  deleted lets ERP drop the code it kept. Nothing changes for the cashier.
- **The package has one SQL file.** `002_staff_pin.sql` and `003_snapshot.sql` are folded into `001_loyalty.sql`
  (the schema they make is unchanged). **Upgrading:** a development database that applied the old files is reset (a
  new database is made afresh); nothing else changes.

## 0.9.1

Needs the same platform as 0.9.0. No database change. Interface only, `ui/dist` rebuilt with Ferrum-Frontend `06bd1a2`.

- A sale's day and time are on the company's clock (the workspace's when it names none), the clock it is priced on;
  they were the browser's. Offline prices take the workspace's clock when the snapshot names no zone, not the device's.
- The return desk writes a sale's day and time as they are kept, and the day a sale comes back until as the day it is.
  A cash movement's day, and the today loyalty points and a card's expiry are counted from, are the workspace's.
- An exchange no longer sends an idempotency key the server never read. A 0.7.1 price book and the stores kept before
  the offline lease are no longer looked for.
- The two routes to the screens apps no longer have (`apps/:app/settings`, `x/:app/:page`) are gone.
- The page starts through the frontend's `mountApp`; the interface lint has no baseline file any more.

## 0.9.0

Server only. No interface or database change.

- **A shift's tax by rate is its sales' own breakdowns.** Every sale and return keeps its tax breakdown as it is priced, so the closing no longer looks for sales without one to work theirs out again from what they recorded: that was for sales made before 0.7.2 kept breakdowns, which no installation holds. A sale that carries no tax adds nothing, as before.
- The tests of an update from 0.6.1 and 0.6.2 (run only with `FERRUM_POS_UPGRADE_DATABASE_URL`) are gone with them.

## 0.8.0

Server only; what only an older till or older rows needed is gone. No interface or database change.

- **`GET /pricebook` is gone.** The till prices offline from `GET /snapshot` since 0.7.1 and nothing else asks for the price book. The route and what only it gave (`engine`, each item's `line`, `currency`, `customer`, `built_at`) are removed; the snapshot reads the register's price book page by page as before.
- **A kept snapshot the server cannot read is an error.** Every version in `pos_snapshot` is ERP's pricing snapshot as this server wrote it; the shape kept before 0.7.2 was never installed anywhere, so an offline sale naming an unreadable one is refused (the till keeps it and sends it again) instead of being recorded as one whose snapshot is gone. A snapshot that is gone, or cannot price the basket, is still a Price Difference.
- **No currency backfill.** Cash movements and closings take their currency from the company when they are made; the upkeep no longer looks every minute for rows made before they kept one.
- **An exchange sent again is made once.** The till's `Idempotency-Key` on `POST /exchange` is not read: each half carries the id the till gave it and keeps while the exchange is unchanged, so the same exchange sent again after a lost answer is refused and nothing is made twice (tested). Sales, online and from the offline queue, go through the platform's records API, which keeps the answer under the key, and their own id refuses a second sale.
- Not done (interface, needs `ui/dist` rebuilt with Ferrum-Frontend): the till still sends that key with an exchange, and still discards a book kept by 0.7.1.

## 0.7.5

A till's offline snapshot is signed with Point of Sale's own key in the platform's vault: 64 hexadecimal digits of a key derived from it for that register and version, kept nowhere. Until now the server's key (`FERRUM_SECRET_KEY`) signed it, which the platform is making its own. Nothing checks a snapshot's signature yet (the till keeps it), so nothing signed before needs that key again; a till that compares signatures sees each register's change once, at the upgrade, for the same version. While the vault is closed the snapshot goes unsigned, as it did on a server without a key, and the log says why. It registers as itself (`hooks.app("pos", …)`) to be given its handle, and needs a platform with the vault (0.3.8 on the platform's main from cdec881). No database or interface change.

## 0.7.4

Interface only (the Rust side is unchanged): two faults a browser walk found.

- **Shift crashed with "N.find is not a function" when reached from the till.** The till and the shift screen cached different shapes (`{rows}` from the records list, a bare array from the shift's own read) under the same query keys (`["pos","modes"]`, `["pos","session",profile,email]`); the till's came first, so the shift read an object as a list. A direct load had nothing cached, which is why only navigation crashed. The shift's reads have their own keys now (`["pos","modes","rows"]`, `["pos","session","rows",...]`), and a test draws the shift with the till's shapes cached.
- **No buyer, no sale.** The server refuses a sale whose register has no default customer and names nobody ("choose a customer"), yet the till showed "Walk-in customer". Now such a register shows "Choose a customer" (required) on the sale and in the payment step, which has its own customer picker (customers the person may read); Complete sale waits until one is chosen or found by the buyer's tax registration (which makes the customer where the register's "A Buyer With a Registration" is Find or Create; with Find Only the step says an existing customer must be chosen). The returns desk for goods with no receipt asks the same. Offline the picker cannot search: a customer already on the sale (kept with it on this device) is used; otherwise the step says to connect. Registers with a default customer are unchanged.
- Not done: Arabic and Hindi for 7 new sentences (their English stands in the two catalogs); customers are not cached on the device for offline search.

## 0.7.3

The till's screens for 0.7.2 (interface only; the Rust side is unchanged), built with Ferrum-Frontend 593b162. The server and the till change together: the offline snapshot's shape changed in 0.7.2, so the 0.7.1 till cannot read it.

- **ERP's pricing engine in the till.** `ui/src/vendor/pricing/` holds ERP's pricing crate built for the browser (`scripts/pricing-wasm.sh`, ERP 477471e = 0.26.0, crate 0.1.0, snapshot schema 1; its `README` names the two files' SHA-256 digests). `lib/pricing.ts` is the one module that takes `{snapshot, basket}` and returns the priced basket, and refuses a snapshot of a schema it does not know. The WebAssembly (650 KB) is its own lazy file: it is fetched and run only when a sale is priced offline, and the till's worker keeps it with its glue so it is there with no network (the page fetches both once online, without running them). `@ferrum/calc` is no longer used by the till. Tested against the real `.wasm` with two of ERP's fixture baskets, to the cent. The entry script is 198.0 KB of its 200 KB.
- **Offline sales priced with it.** The till reads the new snapshot (`catalog`, `prices`; `engine` and each item's `line` are gone), prices the basket with promotions and tax (the promotional price on its line, the promotions taken at payment, the tax by rate in the totals when more than one rate is charged, the free items they add), and sends `price_snapshot` and `till_total` as before. The 0.7.1 notice that promotions are applied only when back online is gone; a basket the snapshot cannot price (an item it does not hold, a day it does not cover) says so and waits for the server. A snapshot kept by 0.7.1 is let go when read and fetched again when next online; until then the till says offline pricing is not available and never guesses. An item's listed price and its rule's discount (for the cap on a cashier's discount and the item tiles) are asked of the same engine, only where the server's prices are not at hand.
- **Returns and exchanges from the server's plan.** The returns desk's refund and exchange arithmetic is gone: `POST /returns/{sale}/plan`, with `out` for an exchange, gives what the goods going out come to, what is carried over, what the customer still pays and the refund per way of paying, and the desk shows exactly that. The desk for goods with no receipt still adds up its exchange (the plan names a sale and there is none).
- **Blind close.** The closing's expected figures are shown only as the server sends them (the report's, else the saved closing's); the till's rules that hid them, and the one that rewrote a refused safe drop's message (the server no longer names the figure), are gone. The shift's sales and takings are not shown to a cashier on a blind register while the shift is open (the server leaves them out of their reports): the closing's own figures appear with the last count.
- Not done: Arabic and Hindi for this release's 3 new words (their English stands in the two catalogs); an offline sale to a named customer is priced without that customer's group (the till does not know it), so a group's rule or promotion is found by the server's check and recorded as a Price Difference; an exchange with no receipt has no server plan.

## 0.7.2

Server only. Builds with ERP 0.26.0 and needs it (`requires: {erp: ">=0.26"}`): merge and release ERP 0.26.0 first.

- **Offline prices from one pricing.** The money logic exists once, in ERP's `ferrum-erp-pricing`; this app's replay
  (`snapshot::replay`) and its copy of `promotion::to_engine` are gone. `GET /snapshot?profile=` is ERP's pricing
  snapshot, schema 1 (ERP's `docs/pricing.md`: the days it prices for, currency and rounding, tax rows, items with
  units and their own rates, the price list's prices by day and unit, pricing rules without a condition, the
  promotions without a code or a first order, the walk-in customer, channel and place), built by
  `ferrum_app_erp::pricing::snapshot` from the register's price book, plus what the till shows and holds a sale to
  (`catalog`: each item's code, name, barcode and group; `barcodes`, `unpriced`, `truncated`, `buyer`). It is
  versioned and signed as before; the version now also changes each day (the snapshot names its days).
- **An offline sale priced again with the snapshot it named**, by the same crate: `replay_total` is the crate's
  total, and the promotions it gave are the sale's: each line's share (`promotion_percent`), the free items they
  added, and `given_promotions` (source `pos:<sale>`, the sale's moment) passed to ERP, which checks them against its
  records, keeps them in `applied_promotions` and counts their use once on submission; ERP does not look for others
  the till did not give. Till sales (online and offline) are in ERP's Promotions Given report. When ERP's records no
  longer take what the till gave (a promotion removed or re-dated since), the paid sale is not refused: it is priced
  as ERP prices it now and the totals' difference is recorded for a person. A snapshot kept by 0.7.1 (another shape)
  cannot be read: such a sale is recorded as a difference whose snapshot is gone.
- **Blind close.** On a register that closes blind, nothing a cashier can read gives an expected figure before that
  way of paying is counted: a refused safe drop no longer names what the drawer holds; until every way is counted the
  closing keeps no sales, refund, tax, paid-in, paid-out, drop or over/short figures (they appear with the last count)
  and its paper (the X report) says it is counted blind; the cashier's reports (Sales Summary, the X and Z report's
  source, Daily Sales, Top Items, Hourly Sales, Returns) leave out the sales of sessions still open on a blind
  register (a POS Manager's show them). Tested: the drop's refusal, the draft closing, its paper, each report for the
  cashier and the manager, and the figures once counted.
- **Exchanges planned by the server.** `POST /returns/{sale}/plan` takes `out` (the goods going out, as sale lines):
  they are priced as a sale to the same customer, and `exchange` says what they come to, what the return carries over
  to them, what the customer still pays (`due`) and what is refunded (`refund`); only `refund` is planned onto ways of
  paying. Partial returns were already planned by line and quantity.
- **A shift's tax rows across the upgrade, exact.** A sale made before sales kept their tax breakdown is broken down
  again at closing from what it recorded (its lines' prices, discounts, promotion shares and item rates, its tax rows)
  with ERP's pricing, and taken only when that gives back its recorded net total and every tax row's amount to the
  unit; so a zero-rated line beside a standard one is no longer put at the row's rate on the whole net total. Only a
  sale whose recorded figures the engine no longer reproduces falls back to the old approximation.
- **Erasure of a buyer** (declared in 0.7.0) is tested: the name and registration on their sales are blanked, the
  sales stay as sold.

New: `given_promotions` on a sale (hidden, read-only). Nothing is asked of an administrator on upgrade.

The till (`ui/`, not rebuilt here) must: load ERP's WebAssembly (`priceBasket`, built by ERP's
`scripts/pricing-wasm.sh` with wasm-bindgen 0.2.129, best shipped as `@ferrum/pricing` beside `@ferrum/calc`); keep
the new snapshot shape (item names and barcodes are under `catalog`, prices under `prices`, the old `engine` and each
item's `line` are gone) and price an offline basket with `priceBasket({snapshot, basket})` at the moment in the
snapshot's time zone, showing the promotional price and the promotions taken instead of its offline notice; drop its
own refund and exchange arithmetic and show `POST /returns/{sale}/plan` (with `out` for an exchange); show the blind
closing's figures only as the server gives them.

## 0.7.1

The till's screens for 0.7.0 (interface only; the Rust side is unchanged), built with Ferrum-Frontend 593b162.

- **Payment step.** A buyer's tax registration and name can be given (the field opens by itself when the register asks for a named buyer): the server finds the customer or says it would make one, tells whether the sale gets a tax invoice, and its refusals (a number the countries do not take, Find Only with no holder, two holders, a sale above the named-buyer limit) are shown as they are. A promotion code is applied and taken off by its own box, and the promotions taken are listed with what each took off. Each way of paying shows what it takes of the bill, the cash handed over and the change given back; a card shows what is left on it after this payment, never its code. The buyer and the codes are kept with the sale on screen and with a sale on hold.
- **Receipts.** Print receipt asks the server for its first printing (`GET /receipt/{sale}`, given once: the button is busy while it is on its way and a second ask is the server's refusal, shown as it is). Print a copy and Gift receipt go through `POST /reprint` (the template marks the copy COPY n; a person whose limits do not allow reprints asks another's PIN, and the business's reprint reasons are chosen from when it has some). Send by message takes an address or number and the buyer's consent (this receipt only, or this and later ones) through `POST /send`. The till's own receipt (`fallbackReceiptHtml`) is only for a sale not yet on the register or a register that cannot be reached, and says on its face that it is not the register's receipt; the till's own shift report (`fallbackShiftHtml`) likewise. The returns desk's Copy of the receipt is the server's copy.
- **Returns desk.** A receipt scanned (or typed whole, then Enter) opens its sale at once, whatever its age; the sale says until when it comes back and the desk says the register's window; a sale the register cannot take back says why in the server's words. The refund starts from `POST /returns/{sale}/plan` for the lines and quantities picked (what goes back through the ways the sale was paid, the rest as the return policy says; what no way can take is offered back as points), each picked line shows what it is worth, and the cashier can still change it. Another person's PIN approves a refund beyond the cashier's limit, as before. An exchange can now be made against the receipt: goods going out are priced by the register and one net payment (the customer pays the difference, or is refunded it) settles the two through `/exchange`.
- **Shift.** Paid in and paid out (with their accounts and reasons) are joined by Drop to the safe (the register's safe account, no reason needed; the server refuses more than the drawer holds), and each movement prints its slip through the server's `pos.cash_slip`. A blind register shows no expected figure, and no takings by way of paying, until that way of paying's count has been sent (the count is saved as the closing's draft, which is what the server answers with the expected figure for the counted ways only); every way must be counted before it closes; a refused drop does not repeat the drawer's figure on a blind register. Over and short are shown per way and in total, with a reason asked once they are known. The shift screen also shows paid in, paid out, the safe drops, the refunds and the tax by rate. The X and Z reports print through the server's `pos.shift_report` on the closing (an empty draft closing is made to print an X report from when none exists; the paper shows the figures as of the closing's last save).
- **Offline prices.** The till keeps the register's snapshot (`GET /snapshot`: prices, taxes, the promotions in the engine's form, the buyer rule, its version and signature) under the offline lease instead of paging the price book, fetched again when half an hour old, when the session changes, or when what is kept has no version. An offline sale now carries `till_total` and, when this device priced it from the snapshot, `price_snapshot` (its version); a sale priced online whose send then failed carries only the total. A sale above the register's named-buyer limit, with no buyer, is held back offline (the server would refuse it after the customer left). **Price differences** (Shift menu, a manager's, `/differences`) lists the Price Differences with the three totals, what differs, and writes what was found (`review`).
- **Promotions offline: not built.** The snapshot carries the promotions that could apply, but this till runs only `@ferrum/calc` (prices, discounts, taxes), so offline it says plainly, where it shows a total and in the payment step, that promotions are taken when the sale reaches the server, disables the promotion code box, and never shows a promotional price it did not work out. What a promotions package beside `@ferrum/calc` needs:
  - In Ferrum-Frontend, `packages/promotions` (`@ferrum/promotions`), shaped like `packages/calc`: `package.json`, `src/index.ts` (the engine's URL for warming, `loadPromotions`, typed `applyPromotions`), the generated `ferrum_erp_promotions.js`, `.d.ts` and `_bg.wasm` committed, so apps still build without Rust. The `@ferrum/*` alias in `packages/build/vite.mjs` already resolves a new package by name.
  - A `build.sh` that builds from the ERP repo (`core/erp`), not Ferrum's: `cargo rustc -p ferrum-erp-promotions --release --features wasm --target wasm32-unknown-unknown --crate-type cdylib`, then `wasm-bindgen --target web --out-dir src --out-name ferrum_erp_promotions`. ERP's `Cargo.lock` pins wasm-bindgen 0.2.130 and Ferrum's 0.2.129, so the two builds need two versions of `wasm-bindgen-cli` (or one lock bump); ERP takes `ferrum-calc` from Ferrum's `main`, which must be the commit `@ferrum/calc` was built from.
  - In the ERP crate, more than `applyPromotions`: the till needs `combined_percent` (decimal arithmetic, not JavaScript floats) and, better, the whole basket pricing that `snapshot::replay` does today inside the POS crate (calc without taxes, promotions, the free items they add in a second pass, each line's combined discount, calc again), which cannot compile to WebAssembly where it is (it reads the kernel). Moving its pure part into the pure crate behind one export (`priceBasket`: the snapshot and a basket in, per-line rate, `promotion_percent`, added lines, `applied_promotions` and the totals out; today `replay` returns the total only) makes the till and the server's re-pricing the same code, so they cannot drift.
  - In the till: `priceOffline` calls it with the cached snapshot (kept now: `promotions`, `warehouse`, `customer_group`, `time_zone`, `channel`), the sale's customer and the moment in the company's time zone; promotions that need a code or a first order stay the server's (the snapshot leaves them out), so the code box stays disabled offline. `main.tsx` warms the second engine file as it warms calc's, and its glue is imported lazily (the entry script is at 198.6 KB of its 200 KB budget).
  - Tests: one basket priced through the server's `replay` and through the wasm, and compared (as ERP does for `to_engine`).
- Not done: Arabic and Hindi for this release's 147 new words (their English stands in the two catalogs); the snapshot's signature is kept but not checked on the device (only the server holds the key).

## 0.7.0

The audit's tier-1 gaps (gaps-2026-11-12, PS-10, PS-16, PS-17, PS-34 to PS-36, PS-42, PS-43, PS-45, PS-53 to PS-55, PS-57, PS-58), server side. Builds with ERP 0.24.1 and the platform's documents, messages and approvals as of 12 November; the till's own screens follow (the list is at the end).

- **A buyer's tax registration on a sale.** A sale takes the number a buyer gives (`buyer_tax_id`, with `buyer_name`). Which customer fields hold a registration, and whether a customer holding one is a registered business, are what the installed countries say through ERP's localization seam (`tax_ids`, `registered_business`): nothing in this app knows a country. The customer holding the number is the sale's customer; none, and the register's **A Buyer With a Registration** (Find or Create, the default, or Find Only) makes one in the register's **Group of a Customer Made at the Till**, serialised per number so two tills never make it twice. A number the countries do not take for a business is refused. With **A Registered Buyer Gets** Tax Invoice (the default) the sale gets its own sales invoice when it is sold (ERP's numbering, print and registrations); Simplified Receipt leaves it to the closing. **Named Buyer Above** (empty: never) refuses a sale above that amount to the walk-in customer with no registration (a rule on the sale, `named_buyer`; its wording is the rule's message). Erasure of the customer blanks `buyer_name` and `buyer_tax_id` on their sales.
- **The receipt is a document template** (`pos.receipt`, `pos.receipt_gift`, edited by the workspace): seller's and buyer's registrations, the tax by rate from the sale's own `tax_breakdown`, prices including or excluding tax, rounding, each tender with change, what is left on a stored-value card (never its code), the promotions taken, the register's header and footer, and a Code 128 barcode of the receipt number for returns. The paper follows the register's print format (80 mm, 58 mm, A4). `GET /receipt/{sale}` gives the first printing, once (an atomic mark under the sale's lock); there was no fixed receipt wording in the server's Rust to move, it is in the till's `lib/pos.ts` and `lib/shift.ts`.
- **Copies, gift receipts and receipts by message.** `POST /reprint` `{profile, sale, kind: copy | gift, reason, approval?}`: a copy says COPY n on its face and is counted (`reprints` on the sale, a `PosReceiptEvent` with who, when, why and by whose approval); a person whose limits do not allow reprints needs another's approval, which covers one copy; when the business has Reprint reasons one is chosen. A gift receipt has no prices. `POST /send` `{profile, sale, to, consent: once | opt_in}` sends the receipt through the message template `pos.receipt_sent` on the channels the workspace has, the receipt attached when it keeps files; the address is in the message log, not on the sale or its event; the event says **This Receipt Only** or **Opted In**, and an opt-in from a named customer puts the address on their record when it has none.
- **Promotions on POS sales.** A POS sale now takes ERP's promotions (channel Point of Sale, a code in `promotion_codes`), keeps what each took off (`applied_promotions`, each line's `promotion_percent`), counts their use once when submitted and gives it back when cancelled; a return gives back the share its original line took. The price book keeps each item as a sale of one prices it, promotions apart.
- **One signed, versioned snapshot for the till offline.** `GET /snapshot?profile=` gives the whole price book, the promotions that could apply over the next 14 days in the form ERP's pure engine takes (those needing a code or a first order stay with the server), the engine's tax rows keyed by position, and the buyer rule; its `version` is a digest of that content (the same book is the same version) and `signature` an HMAC under the server's key when it has one. Each version given out is kept (`pos_snapshot`, 45 days). An offline sale names its `price_snapshot` and the `till_total` it took payment for; the server prices it again with that snapshot by the same two engines the till runs (`snapshot::replay`) and, when the till's total, the snapshot's and the recorded one are not all equal (or the snapshot is gone), records a **Price Difference** for a manager to review. The sale is priced with the data the server holds and stands as the buyer paid it when the payments cover it; one they no longer cover waits as before. A promotion used up meanwhile does not refuse a sale already paid.
- **Returns.** What 0.6.0 built (returns with and without a receipt, the window and refund methods of the register's return policy, approval by PIN, exchanges as one transaction with one net payment) stays; added: a receipt scanned whole is found whatever its age and says until when it comes back (`returns_until`, `window_days`; a sale past the window says so in `blocked`); `POST /returns/{sale}/plan` proposes the refund (the customer's debt cancelled first, then the methods the sale was paid with where the register allows and they have room, the rest onto store credit or out as cash as the policy's new **When the Original Method Cannot Refund** says). Two tills returning the same line at once: the sale is locked while a return is checked and what earlier returns took is read after the lock, so one is told nothing is left (tested).
- **Cash management.** Opening float, paid in and paid out with reasons were there; added: **Safe Drop** movements to the register's **Safe Account** (never more than the drawer holds), **Blind Close** (the closing shows what a method was expected to hold only once it is counted, and every method must be counted to close), a closing that keeps paid in, paid out, dropped to the safe, returns and the tax by rate, the document templates `pos.shift_report` (closing) and `pos.cash_slip` (movement), and the report **POS Shift Report**. Over and short are posted to the register's cash difference account through the ledger as before.
- Backfills and upkeep: cash movements and closings made earlier get the company's currency (the papers read it), a bounded batch a minute; old snapshots are forgotten. Neither assumes a seeded row: with no setting the defaults above apply, tested on a workspace 0.6.2 made, before and after the update.

On upgrade nothing is asked of an administrator: a register with none of the new settings sells, closes and prints as before (buyers found or made, tax invoices, no threshold, counted not blind).

New: Receipt Event, Price Difference (Point of Sale menu); Safe Drop on a cash movement; settings on the register (Buyers and Cash) and the return policy.

Screens that need a change (the interface was not rebuilt): the payment step (buyer's registration and name, promotion code, the buyer rule from the snapshot, print by `GET /receipt` and the receipt by message), the receipt reprint and gift buttons in the returns desk, the returns desk (scan a receipt, the refund plan), the shift screen (cash drop, blind count), the till's offline path (cache `/snapshot`, send `price_snapshot` and `till_total`, price with promotions) and its X and Z reports. The till's promotion pricing offline needs the promotions engine in the browser: `ferrum-erp-promotions` builds with `cargo rustc -p ferrum-erp-promotions --release --features wasm --target wasm32-unknown-unknown --crate-type cdylib` then `wasm-bindgen --target web`, which this repo's `ui/` build does not run (it takes `@ferrum/calc` from Ferrum-Frontend's packages); it needs a build step there, or `@ferrum/promotions` beside `@ferrum/calc`.

## 0.6.2

Builds with ERP 0.22.0 and needs it (`requires: {erp: ">=0.22"}`). ERP 0.22.0 defines `ModeOfPayment` and `ModeOfPaymentAccount` for payment instruments, so the platform refused to load Point of Sale's own entities of the same names beside it.

- **Modes of payment are ERP's.** Point of Sale no longer defines them: a mode of payment and its accounts by company are accounting's, as in ERP. Point of Sale adds its own fields to them as the columns they always were (`mode_type`, `stored_value_kind`, `offline_limit` on the mode, `account`, labelled Till Account, on its row for a company), so every mode, its values and its rows stay where they are, and nothing needs migrating. The seeded modes are seeded as before, by key, never overwriting a mode that is there.
- **One row per company.** A mode's accounts may hold ERP's instruments accounts and the till's account in one row; a second row for the same company is refused (ERP and the till both read the first), and a row with no till account is accepted.
- **Built from its own checkout.** The build script reads where the app is when it runs instead of when it was compiled, so two checkouts sharing one build directory no longer embed each other's packages (a sweep had passed 0.6.1's tests on 0.6.2's packages this way).

On upgrade an administrator sees Mode of Payment under Accounting as well as under Point of Sale, with ERP's Paid by Instrument and Charge for a Bounce beside the till's Type, and ERP's three instruments accounts beside Till Account in each company's row. Nothing is asked of them, in whichever order the two apps are updated.

## 0.6.1

The till's own screens for what 0.6.0 added on the server (interface only; the Rust side is unchanged), built with Ferrum-Frontend 76df9d4.

- **Limits from the server.** The till reads the cashier's limits from `GET /limits` (kept with the shift's data, so it starts offline with them) instead of the register's fixed switches, which answer only until they are known. The server's `beyond` and `allows` are mirrored in `lib/rights.ts` with tests that pin the cases `logic.rs` pins; the refund check mirrors the stored value class. A line editor shows the cap before typing and asks for approval for what goes past it instead of refusing.
- **Approval at the till.** Over a limit (a discount, a price change, a line taken off, a void, a refund, a return without a receipt) the till asks another person: their email (the server offers no list of people who may approve), their PIN (masked, dropped from state before the request goes, never logged) and why. The approval is attached to the sale under the sale's own id. A wrong PIN, a lockout and "may not approve this either" are said plainly. Approvals need the connection, and a sale carrying one is not queued: the till says so. Set my PIN is in the Shift menu.
- **Voids with a reason.** Taking off a line that was rung asks for a reason from the business's list and sends it in `voided_lines`; a finished sale not yet closed is voided from its receipt with a reason (and an approval where the limits ask for one). With no reasons set up, a line comes off as before.
- **Stored value.** A line that sells a card takes its code (scanned, typed, or made by the server and shown once to print or hand over); a card is taken as a tender after its balance, state and expiry are read (`POST /balance`), in part with the rest by another way; a refund goes back onto the card, or onto new store credit. Codes and PINs live in memory for the one request: never in the till's storage, the sales on hold or the queue. Offline a card is refused, whatever the method's offline limit, because taking one offline would mean keeping its code on the device.
- **Returns without a receipt, and exchanges.** In the return desk: a return naming no sale (customer optional, items scanned or searched, condition per line, the price and restocking fee shown before confirming, store credit as the default refund) and an exchange as one flow through `/exchange` (lines back, lines out, one difference to pay or refund). Both need the connection.
- **Invoice now.** A switch on the payment step, shown when a customer is on the sale.
- **A sale on hold that had a card on it.** The card's code is never kept, so a held sale (or a reloaded one) only remembers that a card was on it: putting it on hold says so, the list of held sales marks it, and resuming it asks for the card's code again before it can be paid.
- **The server's own shapes.** The till's calls to the new server routes (approve, PIN, balance, a made code, void, exchange) are in one module with the shapes a walk against a running server recorded, and tests built from those answers. The made code is read from the flat answer of the kind's `prove`.

Arabic and Hindi for the new words (translated by the model, to be reviewed by native speakers).

## 0.6.0

What a business varies at the till, server side (the till's screens follow in a later version; the till of 0.5.2 keeps working, and what it already sends is checked as before).

- **Limits by role** (`PosRoleLimit`): the largest discount by percent and per sale in money, price changes, voiding a line and a sale, the largest refund, returns without a receipt, opening the drawer without a sale, reprints; per role, a register's own row before the row for every register, the most generous of a person's roles applying; a second row for the same role and register (or for every register) is refused when saved. A person none of whose roles has a row keeps the register's discount and price settings (a POS Manager, no limit), so nothing changes on upgrade. `GET /api/app/pos/limits?profile=` gives the till the same record to check before it asks.
- **Approval by another person's PIN** (since 0.11.0 the operations `set_pin` of a register and `approve` of a session): a manager, or anyone whose limits allow it, approves one act on the cashier's till without the cashier signing out. The PIN is kept only as an argon2id hash, five wrong tries lock it for fifteen minutes, and it never reaches a record, a log or an action's audited parameters. The approval (`PosApproval`: who asked, who approved, what, how much, why, the approver's limits then) is for one sale or draft (`sale`: the id the till gives it; none only for opening the drawer) and one act, covers at most the amount approved (a sale changed beyond it needs a new one), is used once, and lapses after the register's Approval Lasts (Minutes) (5 by default) or when the cashier's session closes, which is what handing the till over is. Offline there is no approval: a short PIN cannot be checked on the device without giving it away, so an act beyond the cashier's own limits waits for the connection.
- **Voids with reasons** (`PosReason`, seeded): lines taken off before payment are sent in `voided_lines` with a reason; a sale not yet closed is voided by the `void` action with a reason, by someone who may or with an approval, and keeps who and why.
- **Stored value at the till**, through ERP 0.20's stored value: a gift card or store credit sold or topped up on a line (by its code), taken as a tender in whole or in part (by its code and PIN; `POST /balance` tells the balance, state and expiry first), refunded onto on a return. Such a sale is invoiced when it is submitted (`invoiced_at_sale`), so a card sold at ten is spendable at eleven; the closing only settles it. A card's part of a sale goes back only onto stored value; cash may go back as store credit. Codes are kept as their last four characters (and ERP's hash). Offline, a stored value payment method is refused unless it states an amount it may take offline (`offline_limit`); what the card no longer holds when the sale arrives is written off on the sale and recorded as a shortfall (`PosStockShortfall.amount_short`).
- **Invoice now**: a sale marked `invoice_now` gets its own sales invoice at once and is not invoiced again at closing.
- **Return policy** (`PosReturnPolicy`, named on the register; none keeps returns as they were): the days a sale is taken back within (30), what a return without a receipt comes back at (today's price; or the lowest the register sold it for over a stated window; or typed by the cashier within their refund limit), what it is refunded to (store credit through ERP's stored value by default, or the methods listed), restocking fees by condition, and the clearing method exchanges go through. The register names its damaged and scrap warehouses; each returned line's condition (Resaleable by default) chooses where it goes and its fee.
- **Returns without a receipt** (`without_receipt`): by customer or walk-in, item by item at the policy's price, with one of the business's return reasons, by someone who may or with an approval, refunded as the policy says within the refund limit or approved; their credit note is made at once. Refused offline: the price, approvals and store credit are the server's.
- **Exchanges** (`POST /exchange` `{back, out}`): one transaction of a return (with or without its receipt) and a sale, linked by `exchange`, each priced, taxed and moving stock on its own; what comes back pays for what goes out through the policy's clearing method (netting to nothing at closing), and the customer pays the rest or is refunded it by the return's own rules. Online only. The prices, fees and split are in the pure engine (`logic.rs`).
- **Codes and PINs at rest**: a test searches every table after a card with a PIN is sold, asked about and paid with, and a staff PIN approves: neither a staff PIN nor a card's code or PIN is stored anywhere. Built against ERP 0.20.1.

What the till's screens need (they follow in a later version): role limits from `GET /limits` before asking; the approval dialog (approver, PIN, reason) sending the sale's own id; voided lines with a reason; a card's code and PIN fields on a card line and a card tender, and `POST /balance`; Invoice Now; on returns, a Without a Receipt switch, the return reason, each line's condition and, where the policy says so, its typed price; the exchange screen (what comes back, what goes out, the difference to pay or refund); the policy's price, fee and window mirrored from `logic.rs` for showing totals before saving.

Not in this version: the rule to invoice a buyer with a tax registration at once and the receipt's tax by rate and both parties' registrations (PS-54, PS-55: ERP's localization seam exposes no buyer's registration yet), and reprints marked as copies with their log, the reprint limit and the drawer opened without a sale (PS-53).

## 0.5.2

Rebuilt with Ferrum-Frontend 9e7190c, the design system as tuned after the landed build was reviewed. The left menu's icons are chosen so that none repeats on more than three rows and each fits its row; their drawings load beside the first page instead of inside it, so the page starts lighter; a row that scrolls sideways fades at the edge where there is more, in every browser and with reduced motion; a printed record leaves out empty fields and keeps its totals with the table; menus and popovers sit inside the page's landmarks for assistive technology; a selection bar folds what does not fit into More on a narrow screen. Nothing else changes.

## 0.5.1

The interface follows the upgraded design system, rebuilt with Ferrum-Frontend 76c4fad. Text uses the kit's type roles (nothing under 12px) and controls its height tokens; loading shows skeletons shaped like what is coming; empty, no matches, denied, offline and failed are told apart; status colours come from stored state ids. The interface check now runs the UI lint against an empty baseline. Every key on the till and in the payment dialog is at least 44px (the old touch minimum rendered at 42), and a sale kept on the device is never shown as saved.

## 0.5.0

Two tills offline that sell the last of something: what happens when the second sale arrives is the register's declared policy, and nothing is lost or unexplained (Ferrum's closure review, FEO-026).

- A sale the till kept while it could not reach the server is sent marked Sold Offline.
- When it arrives and takes more than the warehouse holds, the register's Sold Offline Beyond Stock decides: Record and reconcile (the default: the customer paid and took the goods, so the sale is recorded, the warehouse shows what left it, and a Stock Shortfall per item says how much was not there, from which sale, until a manager marks it put right and says how), or Refuse, as an online sale is. Before, such a sale was refused, and the till could only retry it or discard a sale that had happened.
- Sent again after its answer was lost, a sale is recorded once, as before (its key).

## 0.4.13

The reports it defines in code (their titles and parameters) have names in Arabic and Hindi too, with its models' and manifest's (272 each in ui/src/locales/names). Translated by the model, to be reviewed by native speakers.

## 0.4.12

Rebuilt with Ferrum-Frontend 43d7779: the names of its models, fields and manifest in Arabic and Hindi (267 each in ui/src/locales/names, which the platform serves to every page of the workspace, so a record's labels, the launcher and the bar read in the person's language), and the sentences its pages still showed in English (split around a link or a figure, built in code from a template or word by word) whole and translated (300 words each in ui/src/locales). Translated by the model, to be reviewed by native speakers.

## 0.4.11

Rebuilt with Ferrum-Frontend 046a3a2: the sentences its pages built in code (counts, dates, what a toast or a screen reader says) go through t() too, as whole sentences where code chose a word, and carry built-in Arabic and Hindi (264 words each in ui/src/locales, translated by the model and to be reviewed by native speakers).

## 0.4.10

The assistant knows what its records mean in its pages (contributes.shell.assistant): their states, what counts and where figures come from, with questions it suggests asking there.

## 0.4.9

Rebuilt with Ferrum-Frontend 389b2af: its own words carry built-in Arabic and Hindi (253 words each, ui/src/locales, translated by the model and to be reviewed by native speakers), fetched for the page's language only. The labels it keeps in objects, its dialogs, its page titles and the words it keeps in variables go through t() as well, and the names and sizes it shows as they are keep their order right to left. Its pages are drawn once their words are in, and its entry carries only the parts of the kit it uses.

## 0.4.8

Rebuilt with Ferrum-Frontend 1f5981d: an action's link, code or token shown once is kept in a dialog to copy, and on a page that reads right to left, English left untranslated keeps its own order. Its own words go through the kit's t() (188 places), so a workspace's own words for its language reach them, and Admin, Interface words lists them under it (dist/words.json).

## 0.4.7

Rebuilt with Ferrum-Frontend 8a1c2e7: a workspace's own words for its interface (Admin, Interface words) reach its pages as they load; an attachment field that holds a picture shows it; and a value another record already has is said so, where the form said the record had been changed by someone else. Its own screens' margins, paddings, borders, alignment and insets go by the line's start and end, so they mirror right to left as the kit's do; what it places by coordinates (boards, timelines, charts, handles) stays as it was.

## 0.4.6

Rebuilt with Ferrum-Frontend 9d80f4f: right to left, its pages mirror as they read (icons that point along the line, margins and alignment by the line's start and end, arrow keys along it), and the records pages' words are in Arabic and Hindi.

## 0.4.5

Rebuilt with Ferrum-Frontend 204b713: a new record's box whose default is 1 shows ticked, as it is saved. An action's dialog says every refusal, the errors on what the action made (another record's rows) among them, and an action with parameters and a confirmation asks once.

## 0.4.4

A customer's loyalty balance at the till was added up over one page of their point entries: the till asked for 1,000, the server pages at 500, so a long-standing customer's balance left out entries, earned or spent. The till now reads every page.

## 0.4.3

Rebuilt with Ferrum-Frontend b39fffb: its pages show times on a person's own clock when they chose one on their Account page, while today and due dates stay on the workspace's day.

## 0.4.2

A till's sales, held sales, the shift's opening and the X and Z reports are on the workspace's clock. Rebuilt with Ferrum-Frontend d350579, so its records' pages show times on the workspace's clock too, a draft numbered on submit is headed as a draft, and a record of an app that is not installed says so.

## 0.4.1

Rebuilt with Ferrum-Frontend 20d08e5: a record page reads an empty number or check as the server does, so an action whose condition needs one shows, and a workspace's settings open as their one record.

## 0.4.0

The till keeps to the workspace's offline policy (Ferrum docs/offline.md): its price book and what it last knew of the register are kept for the person signed in, under their lease, and forgotten when the lease ends, when someone else signs in on the device, or when they are signed out everywhere; a workspace that keeps nothing on devices sells online only. Queued and held sales are kept until they are sent, whatever the lease says. What was kept before the policy, for anyone on the device, is forgotten once.

## 0.3.3

Rebuilt with Ferrum-Frontend ae13c69: in a workflow state that names what may change, the other fields show read-only, and the fields the state needs show required.

## 0.3.2

Rebuilt with Ferrum-Frontend daeadda: after an action runs, a record page shows what the action said it did rather than only that it is done.

## 0.3.1

Rebuilt with Ferrum-Frontend 89b7cc7: a field's label names its control for assistive technology, and a record whose title is a link shows that record's title, not its id.

## 0.3.0

The till, rebuilt for a cashier with a queue, and the returns and shift screens it was missing.

- **Faster at the till.** The scan box is always ready: a scanner types into it wherever you last
  tapped, and a code sells at once from the price book kept on the device (the server is asked only
  for a code the book does not know). `3*8901234` sells three. Tiles show their price. The keyboard
  does the rest: F2 scan box, F4 pay, F9 hold, F10 sales on hold, F8 returns, F3 change the picked
  line, arrows to pick a line, + and − for its quantity, Delete to remove it. Buttons are larger on
  touch screens, and a phone keeps the total and Pay at the bottom. The sale on screen comes back
  after a reload.
- **Change a line where it stands.** Quantity, a discount, a price where the register allows it, and a
  note that prints under the line on the receipt. What a cashier may change follows the register's
  switches: the most they may give is shown before they type, and what goes past it is not sent. A
  POS manager has no limit.
- **A new pay window.** Pick a way of paying, type what was handed over and the change shows in large
  type. Add a second way for a split payment: what is still due is already filled in. Card and UPI
  references, selling on account to a named customer, loyalty points with the customer's balance, quick
  cash amounts for the currency's notes, and the rounding the currency needs shown as "rounded from".
- **Hold and resume.** Set a sale aside to serve the next customer, and bring it back from "On hold".
  Held sales are kept on the device, so they work offline.
- **Returns at the till.** Find a sale by receipt number or customer (any cashier's: the customer comes
  to whichever till is free), pick the lines and how many come back, say why, and refund the way it was
  paid: what the customer still owes is cancelled first, points go back as points, and money goes back
  through the ways it came in. What the server would refuse is shown before it does. A copy of the
  original receipt can be printed. Returns need a connection.
- **Opening and closing a shift.** Open with a counted float, note by note if you like. Close on one
  page: for every way of paying, what the register expects, what you counted and the difference (short,
  over or right), a cash counter for notes and coins, the reason when the drawer is not as expected,
  cash put in or taken out during the shift, and the Z report to print. A cashier saves the count and
  a POS manager closes the shift; a manager can do both at once. Closing waits while sales made offline
  are still on the device.
- **Safer when the network drops.** Each sale carries its own id, so one sent twice (the answer was lost
  on the way back) is recognised, not sold twice or left stuck as refused. If the device cannot keep a
  sale (its storage is full or blocked) the till says so instead of clearing the screen. The receipt of
  a sale kept on the device lists its goods (it printed blank lines). After the server fails to answer,
  the till prices from the price book at once instead of waiting for it on every scan.
- **Records.** A return carries its reason (Return Reason, shown in the returns report); a sale line
  carries a note; the Z report names each payment method by its id as well as its name; a sale written
  off by a few cents can be returned whole.
- Fixes: opening a register no longer sends floats for pay-later and points methods, which the server
  refused; the receipt of a sale sent online names its way of paying instead of printing an id.
- Printing is the browser's, as before: this release was not tried on a receipt printer.
- Personal data: a person's request now exports the sessions a cashier ran, and says why they are kept: they are cash records.

## 0.2.3

- Selling offline prices as the server does with the platform's newer engine (Ferrum-Frontend
  c04c986, built from Ferrum 4226865, localization.md L0): taxes per unit, reverse charges (shown,
  not charged) and tax rounding per line. The price book carries each item's stock quantity for
  one, so a tax per unit (a deposit per bottle on a six-pack) counts stock units offline too.
- Built with Ferrum-Frontend's current packages: the records frame's pages load when opened, and
  the till's first script stays within the 200 KB budget (192.8 KB).

## 0.2.2

- Installable on its own (Ferrum docs/plan/apps-ui.md §12.5): a till's browser offers to install
  Point of Sale as an app of its own, which opens `/pos/` in its own window with the till's icon,
  beside the workspace's app.

## 0.2.1

- The register's records (lists, forms, reports, apps' screens) load when first opened, so the
  till's first script is 186 KB compressed, within the platform's 200 KB budget (Ferrum
  docs/plan/apps-ui.md §12.9), which the interface's check now enforces. The till itself, and
  selling offline, are unchanged.

## 0.2.0

- Its own interface at `/pos/` (Ferrum docs/plan/apps-ui.md §13): the till, full screen, and the
  register's records (profiles, sessions, sales, closings, loyalty) in the records frame. The till
  moved here from Ferrum-Frontend.
- Sells offline. Its own worker (`/pos/sw.js`) keeps the till's page and files, so it opens
  without a connection; `GET /api/app/pos/pricebook` gives a register's price book, which the till
  keeps on the device and prices sales from with the server's own engine (`@ferrum/calc`, Ferrum's
  crates/calc in WebAssembly), searching and scanning from it too. Sales it cannot send wait on the
  device with who made them and when, and go when the connection, or the person's session, is
  back; the server prices each again, and one whose payments no longer cover it waits for a person.

## 0.1.1

- Requires the ERP app (Ferrum docs/plan/apps-ui.md §13): installing it in a workspace without ERP
  installs ERP whole, with its interface, rather than a few of its packages.

## 0.1.0

- First release as a standalone Ferrum app (previously part of the Ferrum repository).
