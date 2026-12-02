// The customer display (`/pos/display/{profile}`): full screen, opened by the till for a second screen, following it.

import { useEffect, useState } from "react";
import { useParams } from "react-router";
import { t as tr, isolate } from "@ferrum/client";
import { EMPTY, follow, type Shown } from "./lib/display";

export default function DisplayPage() {
  const { profile = "" } = useParams();
  const [shown, setShown] = useState<Shown>(EMPTY);
  useEffect(() => follow(profile, setShown), [profile]);
  return <CustomerDisplay shown={shown} />;
}

export function CustomerDisplay({ shown }: { shown: Shown }) {
  if (shown.done)
    return (
      <section className="pos-display" aria-live="polite">
        <h1>{tr("Thank you")}</h1>
        {shown.done.change && Number(shown.done.change) > 0 && (
          <p className="pos-status pos-status-change">
            {tr("Change")} <strong>{isolate(shown.done.change)}</strong>
          </p>
        )}
      </section>
    );
  if (!shown.lines.length)
    return (
      <section className="pos-display" aria-live="polite">
        <h1>{tr("Welcome")}</h1>
      </section>
    );
  return (
    <section className="pos-display" aria-live="polite">
      {shown.customer && <p className="muted">{isolate(shown.customer)}</p>}
      <ul className="pos-added" aria-label={tr("Items")}>
        {shown.lines.map((l, i) => (
          <li key={`${l.name}-${i}`}>
            <span>
              {isolate(l.name)} <span className="faint">× {l.qty}</span>
            </span>
            <strong>{isolate(l.amount)}</strong>
          </li>
        ))}
      </ul>
      <p className="pos-due">
        {tr("Total")} <strong>{isolate(shown.total)}</strong>
      </p>
    </section>
  );
}
