import { describe, expect, it } from "vitest";
import { clockItems, clockSaid, wantsPlace } from "./clock";
import { devicePosition } from "./position";

describe("the till's clock", () => {
  it("clock_in_and_out_show_only_with_hr", () => {
    expect(clockItems(false, true)).toEqual([]);
    expect(clockItems(true, true).map((c) => [c.kind, c.label, c.refusal])).toEqual([
      ["IN", "Clock in", null],
      ["OUT", "Clock out", null],
    ]);
  });

  it("clock_is_disabled_without_a_connection", () => {
    expect(clockItems(true, false).map((c) => c.refusal)).toEqual(["Clocking needs a connection", "Clocking needs a connection"]);
  });

  it("a_clock_in_says_when_and_who", () => {
    const said = clockSaid({ checkin: "c1", employee_name: "Asha Rao", log_type: "IN", log_time: "2026-12-04T09:02:00Z" });
    expect(said.startsWith("Clocked in at ")).toBe(true);
    expect(said.endsWith(" · Asha Rao")).toBe(true);
    expect(clockSaid({ checkin: "c2", employee_name: "", log_type: "OUT", log_time: "2026-12-04T17:30:00Z" }).startsWith("Clocked out at ")).toBe(true);
  });

  it("a_place_refusal_offers_the_device_position", async () => {
    expect(wantsPlace({ status: 422, fields: [{ field: "latitude", message: "Check in at your work location: this one is without a position" }] })).toBe(true);
    expect(wantsPlace({ status: 422, fields: [{ field: "log_time", message: "The time is ahead of the server's clock" }] })).toBe(false);
    let asked: PositionOptions | undefined;
    const geo = {
      getCurrentPosition: (ok: PositionCallback, _no: PositionErrorCallback, o?: PositionOptions) => {
        asked = o;
        ok({ coords: { latitude: 12.97, longitude: 77.59, accuracy: 15 } } as GeolocationPosition);
      },
    } as unknown as Geolocation;
    expect(await devicePosition(geo)).toEqual({ latitude: "12.97", longitude: "77.59", accuracy: "15" });
    expect(asked).toEqual({ enableHighAccuracy: true, timeout: 10_000 });
    const denied = { getCurrentPosition: (_ok: PositionCallback, no: PositionErrorCallback) => no({ code: 1 } as GeolocationPositionError) } as unknown as Geolocation;
    expect(await devicePosition(denied)).toBeNull();
  });
});
