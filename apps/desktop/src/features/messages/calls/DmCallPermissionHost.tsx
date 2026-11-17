import { useEffect } from "react";

import { useAppLockPhase } from "../../lock/appLockStore";

import { resolveNativeCallPermission } from "./dmCallActions";
import { dmCallNeedsPermission } from "./dmCallModel";
import { dmCallStore, useDmCallStore } from "./dmCallStore";

/**
 * The OS permission step for a call answered on a native surface (#187): the lock screen or
 * CallKit answered while the app was away, so the call's devices wait. Once the app is unlocked
 * and visible, the one permission helper asks; its grant opens the media and a refusal leaves
 * the call connected and muted with the card's notice. Renders nothing.
 */
export function DmCallPermissionHost() {
  const phase = useAppLockPhase();
  const due = useDmCallStore((state) => dmCallNeedsPermission(state.state));
  useEffect(() => {
    if (phase !== "open" || !due) return undefined;
    const run = () => {
      if (document.visibilityState === "visible") void resolveNativeCallPermission(dmCallStore);
    };
    run();
    document.addEventListener("visibilitychange", run);
    return () => document.removeEventListener("visibilitychange", run);
  }, [phase, due]);
  return null;
}
