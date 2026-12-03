// How the till reaches a register's device from the browser: WebUSB or Web Serial (Chrome and Edge on a computer; not
// Firefox, not Safari, not an iPad: those use a gateway or the print dialog). A device is paired once by a person's
// press (the browser asks which), remembered on this computer under the register device's id, and found again on the
// next press without asking. What a write ended as is told apart, because a receipt that never left must be printable
// again and one that may have printed must not: nothing written → `not_sent`; a write that broke off → `unknown`.

/** `sent`: handed to the gateway's ledger, which says what came out (the till settles nothing itself). */
export type Outcome = "printed" | "not_sent" | "unknown" | "sent";
export type Route = "Browser USB" | "Browser Serial";

interface UsbEndpoint { endpointNumber: number; direction: "in" | "out"; type: string }
interface UsbInterface { interfaceNumber: number; alternate: { interfaceClass: number; endpoints: UsbEndpoint[] } }
interface UsbDevice {
  vendorId: number;
  productId: number;
  serialNumber?: string;
  opened: boolean;
  configuration: { interfaces: UsbInterface[] } | null;
  open(): Promise<void>;
  selectConfiguration(n: number): Promise<void>;
  claimInterface(n: number): Promise<void>;
  transferOut(endpoint: number, data: Uint8Array): Promise<{ status: string; bytesWritten: number }>;
}
interface Usb { requestDevice(o: { filters: object[] }): Promise<UsbDevice>; getDevices(): Promise<UsbDevice[]> }
export interface SerialPort {
  getInfo(): { usbVendorId?: number; usbProductId?: number };
  open(o: { baudRate: number }): Promise<void>;
  close(): Promise<void>;
  readable: ReadableStream<Uint8Array> | null;
  writable: WritableStream<Uint8Array> | null;
}
interface Serial { requestPort(): Promise<SerialPort>; getPorts(): Promise<SerialPort[]> }

type Seen = { vendorId?: number; productId?: number; serialNumber?: string };

const nav = () => globalThis.navigator as unknown as { usb?: Usb; serial?: Serial } | undefined;

/** Whether this browser can reach a device by that route. */
export function reachable(route: string): boolean {
  if (route === "Browser USB") return !!nav()?.usb;
  if (route === "Browser Serial") return !!nav()?.serial;
  // A gateway is the server's to reach: any browser prints through it.
  return route === "Second Screen" || route === "Gateway";
}

const KEY = (device: string) => `ferrum.pos.device.${device}`;
function remembered(device: string): Seen | null {
  try {
    return JSON.parse(localStorage.getItem(KEY(device)) ?? "null") as Seen | null;
  } catch {
    return null;
  }
}
function remember(device: string, seen: Seen) {
  try {
    localStorage.setItem(KEY(device), JSON.stringify(seen));
  } catch {
    /* a private window: paired for this page only */
  }
}
export const paired = (device: string) => remembered(device) !== null;
export function forget(device: string) {
  try {
    localStorage.removeItem(KEY(device));
  } catch {
    /* nothing kept */
  }
}

/** Ask the browser for the device (needs a person's press) and remember it for the register device `device`. */
export async function pair(device: string, route: Route): Promise<void> {
  const n = nav();
  if (route === "Browser USB") {
    const d = await n!.usb!.requestDevice({ filters: [] });
    remember(device, { vendorId: d.vendorId, productId: d.productId, serialNumber: d.serialNumber });
  } else {
    const info = (await n!.serial!.requestPort()).getInfo();
    remember(device, { vendorId: info.usbVendorId, productId: info.usbProductId });
  }
}

const same = (a: Seen, b: Seen) => a.vendorId === b.vendorId && a.productId === b.productId && (!a.serialNumber || a.serialNumber === b.serialNumber);

/** The serial port paired for `device`, without asking. */
export async function serialPort(device: string): Promise<SerialPort | null> {
  const seen = remembered(device);
  const ports = seen ? await nav()?.serial?.getPorts() : undefined;
  return ports?.find((p) => same(seen!, { vendorId: p.getInfo().usbVendorId, productId: p.getInfo().usbProductId })) ?? null;
}

async function usbOut(device: string): Promise<{ d: UsbDevice; endpoint: number } | null> {
  const seen = remembered(device);
  const d = seen ? (await nav()?.usb?.getDevices())?.find((x) => same(seen, x)) : undefined;
  if (!d) return null;
  if (!d.opened) await d.open();
  if (!d.configuration) await d.selectConfiguration(1);
  // A printer's interface (class 7) first, else any with a bulk endpoint out (many receipt printers say "vendor").
  const all = d.configuration?.interfaces ?? [];
  const ifaces = [...all.filter((i) => i.alternate.interfaceClass === 7), ...all.filter((i) => i.alternate.interfaceClass !== 7)];
  for (const i of ifaces) {
    const out = i.alternate.endpoints.find((e) => e.direction === "out" && e.type === "bulk");
    if (!out) continue;
    await d.claimInterface(i.interfaceNumber).catch(() => {});
    return { d, endpoint: out.endpointNumber };
  }
  return null;
}

/** Write `bytes` to the register device `device`. Anything that fails before the first byte left is `not_sent`. */
export async function send(device: string, route: Route, baud: number, bytes: Uint8Array): Promise<Outcome> {
  if (route === "Browser USB") {
    let out: Awaited<ReturnType<typeof usbOut>>;
    try {
      out = await usbOut(device);
    } catch {
      return "not_sent";
    }
    if (!out) return "not_sent";
    try {
      const r = await out.d.transferOut(out.endpoint, bytes);
      return r.status === "ok" && r.bytesWritten === bytes.length ? "printed" : "unknown";
    } catch {
      return "unknown";
    }
  }
  let port: SerialPort | null;
  let writer: WritableStreamDefaultWriter<Uint8Array>;
  try {
    port = await serialPort(device);
    if (!port) return "not_sent";
    await port.open({ baudRate: baud || 9600 });
    writer = port.writable!.getWriter();
  } catch {
    return "not_sent";
  }
  try {
    await writer.write(bytes);
    await writer.close();
    return "printed";
  } catch {
    return "unknown";
  } finally {
    writer.releaseLock();
    await port.close().catch(() => {});
  }
}
