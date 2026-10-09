// Horizon pack manifest (design-system 2.6 and 4.4): the palettes, the
// motion profile and the picker miniature load with the app; the art, decor
// and portal kits are lazy chunks.

import type { DecorKit } from "../../theme/decorSlots";
import { definePack, type ArtKit, type PortalKit } from "../../theme/themePack";
import { HORIZON_ART_VERSION } from "./artVersion";
import { HORIZON_MOTION } from "./motionProfile";
import { HORIZON_PALETTES } from "./palettes";
import { PhonePreviewArt } from "./PhonePreviewArt";
import { PreviewArt } from "./PreviewArt";
import { loadHorizonDockMotion } from "./decor/loadDockMotion";

async function loadArt(): Promise<ArtKit> {
  const [place, thumb, avatar, empty] = await Promise.all([
    import("./art/renderPlace"),
    import("./art/renderThumb"),
    import("./art/renderAvatar"),
    import("./art/renderEmpty"),
  ]);
  return {
    renderPlace: place.renderPlace,
    renderThumb: thumb.renderThumb,
    renderAvatar: avatar.renderAvatar,
    renderEmpty: empty.renderEmpty,
  };
}

async function loadPortals(): Promise<PortalKit> {
  const [space, quick, handoff, peer, accent] = await Promise.all([
    import("./portal/spacePortal"),
    import("./portal/quickPortal"),
    import("./portal/handoff"),
    import("./portal/peerAccent"),
    import("./portal/switchAccent"),
  ]);
  return {
    spacePortal: space.spacePortal,
    quickPortal: quick.quickPortal,
    handoff: handoff.handoff,
    peerAccent: peer.peerAccent,
    switchAccent: accent.switchAccent,
  };
}

export const horizonPack = definePack({
  id: "horizon",
  looks: ["horizon-dark"] as const,
  palettes: HORIZON_PALETTES,
  motion: HORIZON_MOTION,
  art: loadArt,
  decor: (): Promise<DecorKit> => Promise.all([
    import("./decor"), loadHorizonDockMotion(),
  ]).then(([module]) => module.horizonDecorKit),
  portals: loadPortals,
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  mobile: () => import("./mobile").then((module) => module.horizonMobileKit),
  // The concept's #voice keeps the Space's own column (the members, with the call's people first).
  voiceContext: "space",
  artVersion: HORIZON_ART_VERSION,
});
