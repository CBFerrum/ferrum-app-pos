# ESC/POS encoder (vendored, not edited)

`receipt-printer-encoder.js` is `dist/receipt-printer-encoder.esm.js` of `@point-of-sale/receipt-printer-encoder` 4.0.1
(MIT, `LICENSE`; a self-contained bundle with its code pages), its source-map line removed.
`receipt-printer-encoder.d.ts` types only what `../../devices/escpos.ts` calls. The till loads it only when a receipt
printer prints (`loadEncoder`), so it is not in the first script.

| | |
|---|---|
| Package | `@point-of-sale/receipt-printer-encoder@4.0.1` (npm) |
| `receipt-printer-encoder.js` | `sha256 489cf4794404ff8070f523401904b9038986f1fb2485cc11381cf6b713adfeb1` |

The WebUSB and Web Serial printer packages the design named (`webusb-receipt-printer` 2.1.0, `webserial-receipt-printer`
2.0.0) are not vendored: their `print` catches a failed write and only logs it, so the till could not tell a receipt
that never left from one that may have printed. `../../devices/usb.ts` and `serial.ts` write through the browser's own
APIs instead.
