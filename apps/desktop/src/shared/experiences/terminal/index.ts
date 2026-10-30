import { lazy } from "react";
import { defaultPortalKit, definePack } from "../../theme/themePack";
import { BrandMark } from "./BrandMark";
import { TERMINAL_MOTION } from "./motionProfile";
import { TERMINAL_PALETTE } from "./palettes";
import { PreviewArt, PhonePreviewArt } from "./PreviewArt";

export const terminalPack = definePack({
  id: "terminal",
  headerDockPriority: "names",
  voiceSharePlacement: "controls",
  looks: ["terminal-dark"] as const,
  palettes: { "terminal-dark": TERMINAL_PALETTE },
  motion: TERMINAL_MOTION,
  brandMark: BrandMark,
  appearanceSettings: lazy(() => import("./ColorSettings")),
  art: () => import("./art"),
  decor: () => import("./decor"),
  mobile: () => import("./mobile").then(module => module.terminalMobileKit),
  portals: defaultPortalKit,
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  voiceContext: "space",
});
