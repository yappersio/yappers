// Night Transit pack manifest (design-system 2.6 and 4.2; the concept mockup
// docs/design/mockups/night/index.html). The manifest is small and eager;
// the art, decor and portal kits load lazily as chunks of their own.

import { definePack, type ArtKit, type PortalKit } from "../../theme/themePack";
import { BrandMark } from "./BrandMark";
import { nightMeta } from "./meta";
import { NIGHT_MOTION } from "./motionProfile";
import type { CSSProperties } from "react";
import { lineColor, NIGHT_PALETTE } from "./palettes";
import { PreviewArt } from "./PreviewArt";
import { PhonePreviewArt } from "./PhonePreviewArt";

async function art(): Promise<ArtKit> {
  const [{ renderAvatar }, { renderEmpty }] = await Promise.all([
    import("./art/renderAvatar"),
    import("./art/renderEmpty"),
  ]);
  return { renderAvatar, renderEmpty };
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
  ...nightMeta,
  regionStyle(spaceId) {
    const line = lineColor(spaceId);
    return { "--space-accent": line, "--night-line": line } as CSSProperties;
  },
  palettes: { "night-dark": NIGHT_PALETTE },
  motion: NIGHT_MOTION,
  art,
  decor: () => import("./decor").then((module) => module.nightDecor),
  portals,
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  brandMark: BrandMark,
  mobile: () => import("./mobile").then((module) => module.nightMobileKit),
  // The mockup keeps the Space's own column (the Peers panel) beside a voice channel's stage.
  voiceContext: "space",
  memberPanel: {
    kind: "peers", grouping: "path", collapsible: false, action: "close", foot: "service",
    metrics: { row: 46, head: 32, gap: 0, avatar: 38 }, count: "members",
  },
});
