// Keeps the host's app icon on the active look (lane app-icon, 2026-11-19):
// desktop always follows the look; mobile follows it only while the device's
// "Match app icon to look" switch is on, and restores the default icon when
// it is off. The first sync runs before the desktop window is revealed, so a
// start shows the new icon without a visible swap.

import { setAppIconLook } from "../../bridge/appIconBridge";
import { appIconPreferenceStore } from "../../state/appearance/appIconPreference";
import { isMobileRuntime } from "../platform/mobileRuntime";
import { appliedAppearanceStore } from "./applyAppearance";
import type { LookId } from "./experiences";

/**
 * The look whose icon the host should show: the active look on desktop, the
 * active look only while opted in on mobile, and null (the default icon)
 * otherwise.
 */
export function requestedIconLook(look: LookId, mobile: boolean, match: boolean): LookId | null {
  return mobile && !match ? null : look;
}

/** Starts following the look and, on mobile, the device switch; returns the cleanup. */
export function startAppIconSync(): () => void {
  const mobile = isMobileRuntime();
  let sent: LookId | null | undefined;
  const apply = () => {
    const look = appliedAppearanceStore.getState().effective.look;
    const next = requestedIconLook(look, mobile, appIconPreferenceStore.getState().match);
    if (next === sent) return;
    sent = next;
    void setAppIconLook(next);
  };
  apply();
  const unsubscribeLook = appliedAppearanceStore.subscribe(apply);
  const unsubscribePreference = mobile ? appIconPreferenceStore.subscribe(apply) : () => undefined;
  return () => {
    unsubscribeLook();
    unsubscribePreference();
  };
}
