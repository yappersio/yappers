// Open Sky pack manifest (design-system 2.6 and 4.1): the palettes, the
// motion profile and the picker miniature load with the app; the art, decor
// and portal kits are lazy chunks.

import type { DecorKit } from "../../theme/decorSlots";
import { definePack, type ArtKit, type PortalKit } from "../../theme/themePack";
import { SKY_ART_VERSION } from "./artVersion";
import { SKY_MOTION } from "./motionProfile";
import { SKY_PALETTES } from "./palettes";
import { PreviewArt } from "./PreviewArt";
import { PhonePreviewArt } from "./PhonePreviewArt";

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
  const [space, quick, hand, peer, accent] = await Promise.all([
    import("./portal/spacePortal"),
    import("./portal/quickPortal"),
    import("./portal/handoff"),
    import("./portal/peerAccent"),
    import("./portal/switchAccent"),
  ]);
  return {
    spacePortal: space.spacePortal,
    quickPortal: quick.quickPortal,
    handoff: hand.handoff,
    peerAccent: peer.peerAccent,
    switchAccent: accent.switchAccent,
  };
}

export const skyPack = definePack({
  id: "sky",
  looks: ["sky-light", "sky-dark"] as const,
  palettes: SKY_PALETTES,
  motion: SKY_MOTION,
  art: loadArt,
  decor: (): Promise<DecorKit> => import("./decor").then((module) => module.skyDecorKit),
  portals: loadPortals,
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  mobile: () => import("./mobile").then((module) => module.skyMobileKit),
  // The concept's voice stage takes the context sheet's room: no column beside it.
  voiceContext: "none",
  artVersion: SKY_ART_VERSION,
});
