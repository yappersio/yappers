// The nav column's footer (design-system 9.7, 5.3.9): the voice panel while
// this device is in a voice channel (the existing `ScopedVoicePanelContainer`,
// now on every route, fixing F-03) above the identity strip. Both are cards
// with their own surfaces; the footer never remounts on route changes and is
// part of the nav region, travelling with the nav sheets through a portal
// (design-system 5.3.9, as amended).

import type { ProfileSnapshot } from "../../bridge/backend";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { DmCallPanelContainer } from "../../features/messages/calls/DmCallPanel";
import { ScopedVoicePanelContainer } from "../../features/scopedSpaces/ScopedVoicePanel";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { coarseNetworkState } from "./GlobalStatusEdge";
import { IdentityStrip } from "./IdentityStrip";

export interface NavFooterProps {
  accountId: string;
  profile: ProfileSnapshot | null;
  spaces: readonly ScopedSpaceSummary[];
}

export function NavFooter({ accountId, profile, spaces }: NavFooterProps) {
  const deviceId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.deviceId
      : null,
  );
  const online = useCanonicalStore((state) =>
    state.loadState.kind === "ready"
      ? coarseNetworkState(state.loadState.snapshot.backend.network.state).tone === "running"
      : null,
  );
  return (
    <>
      <div data-scope="shell" data-part="voice-slot">
        <ScopedVoicePanelContainer accountId={accountId} spaces={spaces} />
        <DmCallPanelContainer accountId={accountId} />
      </div>
      <IdentityStrip accountId={accountId} profile={profile} deviceId={deviceId} online={online} />
    </>
  );
}
