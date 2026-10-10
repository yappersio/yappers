// A direct-message composer's typing signals: one `createDmTypingSender` per friend, ended when
// the composer leaves the conversation or the user turns typing indicators off. The sender's
// rules are in `dmTyping.ts`.
//
// "Typing indicators" in Settings > Privacy covers direct messages too: off, this device neither
// sends nor shows typing. The backend holds the choice for Spaces only, so the conversation
// enforces it here, and fails closed: nothing is sent or shown until the choice has been read.

import { useEffect, useMemo } from "react";

import { sendDmTyping } from "../../bridge/dmTypingBridge";
import {
  presenceSettingsStore,
  usePresenceSettings,
} from "../settings/presenceSettingsStore";

import { createDmTypingSender, type DmTypingSender } from "./dmTyping";

/** Whether this device sends and shows typing in direct messages (the user's choice). */
export function useDmTypingEnabled(): boolean {
  // The shell reads the choice at start; a screen shown without it asks once.
  useEffect(() => {
    if (presenceSettingsStore.getState().phase === "idle") {
      void presenceSettingsStore.getState().load();
    }
  }, []);
  return usePresenceSettings(
    (state) => (state.pending ?? state.settings)?.typingIndicators === true,
  );
}

/** The typing signals of the composer of the conversation with `peerAccountId`. */
export function useDmTypingSender(peerAccountId: string): DmTypingSender {
  const enabled = useDmTypingEnabled();
  const sender = useMemo(
    () =>
      createDmTypingSender({
        send: (typing) => sendDmTyping(peerAccountId, typing).then((response) => response.outcome),
        now: () => performance.now(),
      }),
    [peerAccountId],
  );

  // Leaving the conversation, or the composer, ends the signal.
  useEffect(() => () => sender.stop(), [sender]);
  useEffect(() => sender.setEnabled(enabled), [enabled, sender]);

  return sender;
}
