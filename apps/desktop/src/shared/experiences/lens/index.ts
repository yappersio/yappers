// Aperture pack manifest (design-system 2.6 and 4.3): the palettes, the
// motion profile and the picker miniature load with the app; the art, decor
// and portal kits are lazy chunks.

import type { DecorKit } from "../../theme/decorSlots";
import { definePack, type ArtKit, type PortalKit } from "../../theme/themePack";
import { lensMeta } from "./meta";
import { LENS_MOTION } from "./motionProfile";
import { LENS_PALETTES } from "./palettes";
import { PreviewArt } from "./PreviewArt";
import { PhonePreviewArt } from "./PhonePreviewArt";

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

export const lensPack = definePack({
  ...lensMeta,
  sheetScope: "lens-sheet",
  palettes: LENS_PALETTES,
  motion: LENS_MOTION,
  art: loadArt,
  decor: (): Promise<DecorKit> => import("./decor").then((module) => module.lensDecor),
  portals: loadPortals,
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  mobile: () => import("./mobile").then((module) => module.lensMobileKit),
  // The concept's #voice keeps a context column: the voice session (connection, audio).
  voiceContext: "session",
  memberPanel: {
    kind: "members", grouping: "presence", collapsible: false, action: "find", foot: "facts",
    metrics: { row: 46, head: 30, gap: 10, avatar: 38 }, count: "total",
    onlineHead: "here-now", offlineHead: "away",
  },
  activityTrafficSlots: 8,
});
