import { lazy } from "react";
import { terminalPaints } from "../../../state/appearance/terminalColors";
import { definePack } from "../../theme/themePack";
import { BrandMark } from "./BrandMark";
import { terminalMeta } from "./meta";
import { TERMINAL_MOTION } from "./motionProfile";
import { TERMINAL_PALETTE } from "./palettes";
import { PreviewArt, PhonePreviewArt } from "./PreviewArt";

export const terminalPack = definePack({
  ...terminalMeta,
  portalFallback: true,
  headerDockPriority: "names",
  voiceSharePlacement: "controls",
  roleSurfaces: colors => { const p = terminalPaints(colors); return [p.ink, p.line]; },
  palettes: { "terminal-dark": TERMINAL_PALETTE },
  motion: TERMINAL_MOTION,
  brandMark: BrandMark,
  appearanceSettings: lazy(() => import("./ColorSettings")),
  art: () => import("./art"),
  decor: () => import("./decor"),
  mobile: () => import("./mobile").then(module => module.terminalMobileKit),
  portals: () => import("./portals").then(module => module.portals),
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  voiceContext: "space",
  profileBannerSource: "shared-dark",
  memberPanel: {
    kind: "members", grouping: "presence", collapsible: false, action: "close", foot: "none",
    metrics: { row: 46, head: 40, gap: 0, avatar: 38 }, count: "total",
  },
  bubbleRadiusMax: null,
});
