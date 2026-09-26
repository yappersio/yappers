// The nav column's footer (design-system 9.7, 5.3.9): the voice panel while
// this device is in a voice channel (the existing `ScopedVoicePanelContainer`,
// now on every route, fixing F-03) above the identity strip. Both are cards
// with their own surfaces; the footer never remounts on route changes and
// stays on screen through every portal, where `NavFooterMirror` renders this
// same component above the portal layers.

import type { ProfileSnapshot } from "../../bridge/backend";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { ScopedVoicePanelContainer } from "../../features/scopedSpaces/ScopedVoicePanel";
import { IdentityStrip } from "./IdentityStrip";

export interface NavFooterProps {
  accountId: string;
  profile: ProfileSnapshot | null;
  spaces: readonly ScopedSpaceSummary[];
  mirror?: boolean;
}

export function NavFooter({ accountId, profile, spaces, mirror = false }: NavFooterProps) {
  return (
    <>
      <div data-scope="shell" data-part="voice-slot">
        <ScopedVoicePanelContainer accountId={accountId} spaces={spaces} />
      </div>
      <IdentityStrip accountId={accountId} profile={profile} mirror={mirror} />
    </>
  );
}
