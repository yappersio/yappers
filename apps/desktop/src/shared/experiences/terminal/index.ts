import { lazy } from "react";
import { terminalPaints } from "../../../state/appearance/terminalColors";
import { definePack } from "../../theme/themePack";
import { BrandMark } from "./BrandMark";
import { TERMINAL_MOTION } from "./motionProfile";
import { TERMINAL_PALETTE } from "./palettes";
import { PreviewArt, PhonePreviewArt } from "./PreviewArt";

export const terminalPack = definePack({
  id: "terminal",
  portalFallback: true,
  headerDockPriority: "names",
  voiceSharePlacement: "controls",
  roleSurfaces: colors => { const p = terminalPaints(colors); return [p.ink, p.line]; },
  looks: ["terminal-dark"] as const,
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
});
