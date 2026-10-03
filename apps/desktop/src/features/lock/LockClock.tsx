// The lock screen's clock: the time large and the date under it, on the look's art like a
// screensaver's. It changes once a minute, on the minute (one timer, aligned to the boundary), and
// at once when the window comes back after a sleep.

import { useEffect, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { formatClockDate, formatClockTime, msUntilNextMinute } from "./lockModel";

/** The current time, updated when the minute changes and when the window is shown again. */
export function useMinuteClock(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    let timer = 0;
    const tick = () => {
      window.clearTimeout(timer);
      const current = Date.now();
      setNow(current);
      timer = window.setTimeout(tick, msUntilNextMinute(current));
    };
    timer = window.setTimeout(tick, msUntilNextMinute(Date.now()));
    const onVisible = () => {
      if (document.visibilityState === "visible") tick();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, []);
  return now;
}

export function LockClockView({ now, localeTag }: { now: number; localeTag: string }) {
  return (
    <div data-scope="lock" data-part="clock"
      className="hub-has-scope hub-scope-lock hub-has-part hub-part-clock"
    >
      <time data-scope="lock" data-part="time" dateTime={new Date(now).toISOString()}
        className="hub-has-scope hub-scope-lock hub-has-part hub-part-time"
      >
        {formatClockTime(now, localeTag)}
      </time>
      <p data-scope="lock" data-part="date" data-type="body"
        className="hub-has-scope hub-scope-lock hub-has-part hub-part-date"
      >
        {formatClockDate(now, localeTag)}
      </p>
    </div>
  );
}

export function LockClock() {
  const { localeTag } = useI18n();
  return <LockClockView now={useMinuteClock()} localeTag={localeTag} />;
}
