import { useMemo } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { ScopedTypingLineView } from "../scopedSpaces/ScopedTypingLine";
import { typingSegments } from "../scopedSpaces/scopedTyping";

import { useDmPeerTyping } from "./dmTypingWatch";
import { useDmTypingEnabled } from "./useDmTypingSender";

/**
 * Whether the friend types in a direct-message conversation, in the line above its composer:
 * "Aiko is typing...", drawn in each look's own way as a Space channel's line is (the same view,
 * `ScopedTypingLineView`). It reads the backend's typing events (`dmTypingWatch.ts`) and shows
 * nothing while this device has typing indicators off. Nobody typing is an empty line that keeps
 * its room (or, where the look keeps none, takes none).
 */
export function DmTypingLine({
  accountId,
  peerAccountId,
  peerName,
}: {
  accountId: string;
  peerAccountId: string;
  peerName: string;
}) {
  const { messages } = useI18n();
  const words = messages.presence.typing;
  const typing = useDmPeerTyping(accountId, peerAccountId);
  const enabled = useDmTypingEnabled();
  const on = typing && enabled;
  const segments = useMemo(() => {
    if (!on) return null;
    return typingSegments([{ accountId: peerAccountId, name: peerName, known: true }], words);
  }, [on, peerAccountId, peerName, words]);
  return <ScopedTypingLineView segments={segments} />;
}
