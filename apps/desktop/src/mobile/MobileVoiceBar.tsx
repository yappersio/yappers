import { createContext, useContext } from "react";
import type { ScopedSpaceSummary } from "../bridge/scopedSpacesBridge";
import { VoiceChip } from "../app/shell/VoiceChip";
import { DmCallChip } from "../features/messages/calls/DmCallChip";

export const MobileVoiceContext = createContext<{ accountId: string; spaces: readonly ScopedSpaceSummary[] } | null>(null);

/** Confirmed sessions use the existing controls directly above the composer. */
export function MobileVoiceBar() {
  const owner = useContext(MobileVoiceContext);
  if (!owner) return null;
  return <div className="mobile-call-bar"><VoiceChip {...owner} /><DmCallChip /></div>;
}
