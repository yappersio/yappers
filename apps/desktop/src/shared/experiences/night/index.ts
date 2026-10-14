// Night Transit pack manifest (design-system 2.6 and 4.2; the concept mockup
// docs/design/mockups/night/index.html). The manifest is small and eager;
// the art, decor and portal kits load lazily as chunks of their own.

import { definePack, type ArtKit, type PortalKit } from "../../theme/themePack";
import { NIGHT_MOTION } from "./motionProfile";
import { NIGHT_PALETTE } from "./palettes";
import { PreviewArt } from "./PreviewArt";
import { PhonePreviewArt } from "./PhonePreviewArt";

async function art(): Promise<ArtKit> {
  const [{ renderPlace }, { renderThumb }, { renderAvatar }, { renderEmpty }] = await Promise.all([
    import("./art/renderPlace"),
    import("./art/renderThumb"),
    import("./art/renderAvatar"),
    import("./art/renderEmpty"),
  ]);
  return { renderPlace, renderThumb, renderAvatar, renderEmpty };
}

async function portals(): Promise<PortalKit> {
  const [{ spacePortal }, { quickPortal }, { handoff }, { peerAccent }, { switchAccent }] = await Promise.all([
    import("./portal/spacePortal"),
    import("./portal/quickPortal"),
    import("./portal/handoff"),
    import("./portal/peerAccent"),
    import("./portal/switchAccent"),
  ]);
  return { spacePortal, quickPortal, handoff, peerAccent, switchAccent };
}

export const nightPack = definePack({
  id: "night",
  looks: ["night-dark"] as const,
  palettes: { "night-dark": NIGHT_PALETTE },
  motion: NIGHT_MOTION,
  art,
  decor: () => import("./decor").then((module) => module.nightDecor),
  portals,
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  mobile: () => import("./mobile").then((module) => module.nightMobileKit),
  // The mockup keeps the Space's own column (the Peers panel) beside a voice channel's stage.
  voiceContext: "space",
});
