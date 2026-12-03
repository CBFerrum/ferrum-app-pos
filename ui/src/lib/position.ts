// This device's position for HR's place rule (POS-CLOCK), loaded only when HR asks for one.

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
