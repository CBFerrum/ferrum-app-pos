# zxing-wasm's reader (vendored, not edited)

The till reads a barcode with the camera through the browser's `BarcodeDetector` when it has one, and otherwise
through this, loaded only when the camera button is pressed (`../../devices/camera.ts`), its WebAssembly fetched from
this app (`locateFile` points at `zxing_reader.wasm` here; the package's default is a public CDN).

| | |
|---|---|
| Package | `zxing-wasm@3.1.7` (npm), MIT (`LICENSE`); zxing-cpp underneath, Apache-2.0 |
| `reader/index.js` (`dist/es/reader/index.js`) | `sha256 6b4b04745bb162895f11ccf5857ad9d4a9f0480d924777e54afea18b05425ac1` |
| `share.js` (`dist/es/share.js`) | `sha256 97918658d3acbdfb28ffdfbb81557141da2a402ee99404a6970a9187ea906c66` |
| `zxing_reader.wasm` (`dist/reader/zxing_reader.wasm`) | `sha256 33c8c50be17d0bb05454b4fd3ffb5b5ab9a8e8d1c0ebeb21a1adf4a89c1a8b59` |

`reader/index.d.ts` types only what the till calls. To update: take the same three files from the package's `dist`,
and change this table.
