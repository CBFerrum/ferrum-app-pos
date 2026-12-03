// The till's Clock in and Clock out (POS-CLOCK): what the till says after a press, and whether HR's refusal asks for a place.

import { formatMoment, t } from "@ferrum/client";
import type { ClockAnswer } from "./server";

/** The Shift menu's clock items: none without the connector with HR; refused, in words, without a connection. */
export function clockItems(available: boolean, online: boolean): { kind: "IN" | "OUT"; label: string; refusal: string | null }[] {
  if (!available) return [];
  const refusal = online ? null : t("Clocking needs a connection");
  return [
    { kind: "IN", label: t("Clock in"), refusal },
    { kind: "OUT", label: t("Clock out"), refusal },
  ];
}

/** "Clocked in at 09:02 · Asha". */
export function clockSaid(a: ClockAnswer): string {
  const time = formatMoment(a.log_time, { timeStyle: "short" });
  const said = a.log_type === "IN" ? t("Clocked in at {time}", { time }) : t("Clocked out at {time}", { time });
  return a.employee_name ? `${said} · ${a.employee_name}` : said;
}

/** HR refused for want of a place (the field `latitude`): the till offers this device's position. */
export function wantsPlace(e: unknown): boolean {
  const fields = (e as { fields?: { field?: string }[] } | null)?.fields;
  return Array.isArray(fields) && fields.some((f) => f.field === "latitude");
}

/** This device's position, asked once (high accuracy, 10 s); null when denied, unavailable or too slow. */
export function devicePosition(geo: Geolocation | undefined = globalThis.navigator?.geolocation): Promise<{ latitude: string; longitude: string; accuracy: string } | null> {
  if (!geo) return Promise.resolve(null);
  return new Promise((done) =>
    geo.getCurrentPosition(
      (p) => done({ latitude: String(p.coords.latitude), longitude: String(p.coords.longitude), accuracy: String(p.coords.accuracy) }),
      () => done(null),
      { enableHighAccuracy: true, timeout: 10_000 },
    ),
  );
}
