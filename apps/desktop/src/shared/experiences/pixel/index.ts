// Pixel City pack manifest (design-system 2.6 and 4.5): the palettes and
// motion profile are eager; the art, decor and portal kits are lazy chunks.

import { definePack } from "../../theme/themePack";
import { BrandMark } from "./BrandMark";
import { pixelMeta } from "./meta";
import { PIXEL_MOTION } from "./motionProfile";
import { PIXEL_DARK_PALETTE, PIXEL_LIGHT_PALETTE } from "./palettes";
import { PreviewArt } from "./PreviewArt";
import { PhonePreviewArt } from "./PhonePreviewArt";
import { pixelSpaceMenu } from "./spaceMenu";

export const pixelPack = definePack({
  ...pixelMeta,
  palettes: { "pixel-light": PIXEL_LIGHT_PALETTE, "pixel-dark": PIXEL_DARK_PALETTE },
  motion: PIXEL_MOTION,
  art: async () => {
    const [avatar, empty] = await Promise.all([
      import("./art/renderAvatar"),
      import("./art/renderEmpty"),
    ]);
    return {
      renderAvatar: avatar.renderAvatar,
      renderEmpty: empty.renderEmpty,
    };
  },
  decor: () => import("./decor").then((module) => module.pixelDecor),
  portals: async () => {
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
  },
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  brandMark: BrandMark,
  spaceMenu: pixelSpaceMenu,
  mobile: () => import("./mobile").then((module) => module.pixelMobileKit),
  // The concept's #voice gives the stage the whole width: no context column beside a voice channel.
  voiceContext: "none",
  memberPanel: {
    kind: "members", grouping: "presence", collapsible: false, action: "close", foot: "shelf",
    metrics: { row: 46, head: 36, gap: 0, avatar: 38 }, count: "total",
    onlineHead: "here-now",
  },
  integerScaleArt: true,
});
