// 0.0.1 test #171: quiet, content-free facts under the lock card, so a locked
// app still feels alive: a pulse, the Spaces this device mirrors, the friends'
// backups it holds and the connection mode. The host sends counts only; no
// name, message, Space or friend reaches this layer (T30).
import { useEffect, useState } from "react";

import { readLockIndicators, type LockIndicators } from "../../bridge/lockIndicatorsBridge";
import { useI18n } from "../../i18n/I18nProvider";

/** How often the lock screen re-reads the counts while it stays open. */
const REFRESH_MS = 30_000;

export function LockIndicatorsView({ indicators }: { indicators: LockIndicators | null }) {
  const { messages } = useI18n();
  const text = messages.lock.ambient;
  if (indicators === null) return null;
  const facts = [
    ...(indicators.mirroredSpaces > 0 ? [text.mirroring(indicators.mirroredSpaces)] : []),
    ...(indicators.heldBackups > 0 ? [text.holdingBackups(indicators.heldBackups)] : []),
    indicators.privateMode ? text.privateMode : text.standardMode,
  ];
  return (
    <div data-scope="lock" data-part="ambient"
      className="hub-has-scope hub-scope-lock hub-has-part hub-part-ambient"
    >
      <span data-scope="lock" data-part="pulse" aria-hidden="true"
        className="hub-has-scope hub-scope-lock hub-has-part hub-part-pulse"
      />
      <span data-scope="lock" data-part="ambient-copy" data-type="caption"
        className="hub-has-scope hub-scope-lock hub-has-part hub-part-ambient-copy"
      >{[text.active, ...facts].join(" · ")}</span>
    </div>
  );
}

/** Re-reads the counts while the lock screen is mounted; a failed read keeps
 * the last facts rather than saying anything about the account. */
export function LockIndicators() {
  const [indicators, setIndicators] = useState<LockIndicators | null>(null);
  useEffect(() => {
    let active = true;
    const load = () => {
      void readLockIndicators().then(
        (value) => {
          if (active) setIndicators(value);
        },
        () => undefined,
      );
    };
    load();
    const timer = window.setInterval(load, REFRESH_MS);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, []);
  return <LockIndicatorsView indicators={indicators} />;
}
