// Owner-approved activity status (2026-11-30): the desktop sampler. It runs
// only while the master switch is on, samples every 15 seconds, and clears
// the shared activity when the setting turns off or the account changes.
// Phones never sample: their OS forbids process enumeration.

import { useEffect } from "react";

import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import {
  ACTIVITY_DETECT_INTERVAL_MS,
  activityStatusStore,
  useActivityStatus,
} from "./activityStatusStore";

export function ActivityStatusOwner({ accountId }: { accountId: string }) {
  return isMobileRuntime() ? null : <DesktopActivityStatusOwner accountId={accountId} />;
}

function DesktopActivityStatusOwner({ accountId }: { accountId: string }) {
  const enabled = useActivityStatus((state) => state.settings?.enabled === true);
  useEffect(() => {
    void activityStatusStore.getState().load();
  }, [accountId]);
  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    const tick = () => {
      if (!cancelled) void activityStatusStore.getState().tick();
    };
    tick();
    const timer = setInterval(tick, ACTIVITY_DETECT_INTERVAL_MS);
    return () => {
      cancelled = true;
      clearInterval(timer);
      void activityStatusStore.getState().stop();
    };
  }, [enabled, accountId]);
  return null;
}
