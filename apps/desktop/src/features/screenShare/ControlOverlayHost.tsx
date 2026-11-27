// The sharer's control indicators: the soft glow around the controlled monitor and the corner
// "X is controlling · Stop" pill (`src-tauri/src/screen_share_overlay.rs`), plus the toast when
// control ends on its own (ten minutes idle, a flood, the screen locking). Mounted once by the
// shell beside the draw toasts, so the glow stays while any panel is closed. Renders nothing.

import { useEffect, useRef } from "react";

import { showControlOverlay } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { knownContactProfile } from "../people/knownContactProfiles";
import { useKnownMemberNames } from "../people/personName";

import {
  glowColorOf,
  useControlBlocked,
  useControlEnded,
  useControlGlow,
  useSharerControls,
} from "./controlStore";
import { currentShareControlTarget } from "./shareControl";

export function ControlOverlayHost(): null {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const controls = useSharerControls();
  const glow = useControlGlow();
  const ended = useControlEnded();
  const blocked = useControlBlocked();
  const names = useKnownMemberNames();
  const shown = useRef(false);
  const seenEnd = useRef(0);
  const seenBlocked = useRef(0);

  useEffect(() => {
    if (isMobileRuntime()) return;
    const controller = controls.controller;
    if (controller === null) {
      if (shown.current) {
        shown.current = false;
        const target = currentShareControlTarget();
        if (target !== null) {
          void showControlOverlay(target, false, "", false, "#ffffff", text.stop, "").catch(() => undefined);
        }
      }
      return;
    }
    const name = names.get(controller.accountId)
      ?? (knownContactProfile(controller.accountId)?.displayName.trim()
        || messages.people.unnamedPerson(controller.accountId.slice(0, 4).toUpperCase()));
    const target = currentShareControlTarget();
    if (target === null) return;
    shown.current = true;
    void showControlOverlay(target, true, name, glow, glowColorOf(), text.stop, text.controlActive(name)).catch(() => undefined);
  }, [controls.controller, glow, names, messages.people]);

  useEffect(() => {
    if (ended === null || ended.seq <= seenEnd.current) return;
    seenEnd.current = ended.seq;
    toast.show({
      tone: "info",
      title: text.controlEnded(ended.reason),
      owner: "screen-share",
      dedupeKey: `control-ended-${ended.seq}`,
    });
  }, [ended, text]);

  useEffect(() => {
    if (blocked === null || blocked.seq <= seenBlocked.current) return;
    seenBlocked.current = blocked.seq;
    toast.show({
      tone: "warning",
      title: text.controlBlocked(blocked.reason),
      owner: "screen-share",
      dedupeKey: `control-blocked-${blocked.seq}`,
    });
  }, [blocked, text]);

  return null;
}
