// Horizon pack manifest (design-system 2.6 and 4.4): the palettes, the
// motion profile and the picker miniature load with the app; the art, decor
// and portal kits are lazy chunks.

import type { DecorKit } from "../../theme/decorSlots";
import { definePack, type ArtKit, type PortalKit } from "../../theme/themePack";
import { BrandMark } from "./BrandMark";
import { horizonMeta } from "./meta";
import { HORIZON_MOTION } from "./motionProfile";
import { HORIZON_PALETTES } from "./palettes";
import { PhonePreviewArt } from "./PhonePreviewArt";
import { PreviewArt } from "./PreviewArt";

async function loadArt(): Promise<ArtKit> {
  const [avatar, empty] = await Promise.all([
    import("./art/renderAvatar"),
    import("./art/renderEmpty"),
  ]);
  return {
    renderAvatar: avatar.renderAvatar,
    renderEmpty: empty.renderEmpty,
  };
}

async function loadPortals(): Promise<PortalKit> {
  const [fade, peer, accent] = await Promise.all([
    import("./portal/fade"),
    import("./portal/peerAccent"),
    import("./portal/switchAccent"),
  ]);
  // Every travel is the same calm fade (0.0.1 test #124): no art moves.
  return {
    spacePortal: fade.fadeTravel,
    quickPortal: fade.fadeTravel,
    handoff: fade.fadeTravel,
    peerAccent: peer.peerAccent,
    switchAccent: accent.switchAccent,
  };
}

export const horizonPack = definePack({
  ...horizonMeta,
  voiceSharePlacement: "controls",
  palettes: HORIZON_PALETTES,
  motion: HORIZON_MOTION,
  art: loadArt,
  decor: (): Promise<DecorKit> => import("./decor").then((module) => module.horizonDecorKit),
  portals: loadPortals,
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  brandMark: BrandMark,
  mobile: () => import("./mobile").then((module) => module.horizonMobileKit),
  // The concept's #voice keeps the Space's own column (the members, with the call's people first).
  voiceContext: "space",
  memberPanel: {
    kind: "members", grouping: "presence", collapsible: false, action: "invite", foot: "mesh",
    metrics: { row: 46, head: 28, gap: 6, avatar: 38 }, count: "online-of-total",
  },
  navOrientation: "vertical",
  ownsWorldSlots: true,
  lockAtEnd: true,
});
