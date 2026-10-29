import { lazy } from "react";
import { defaultArtKit, defaultPortalKit, definePack } from "../../theme/themePack";
import { BrandMark } from "./BrandMark";
import { TERMINAL_MOTION } from "./motionProfile";
import { TERMINAL_PALETTE } from "./palettes";
import { PreviewArt, PhonePreviewArt } from "./PreviewArt";

export const terminalPack = definePack({
  id: "terminal",
  looks: ["terminal-dark"] as const,
  palettes: { "terminal-dark": TERMINAL_PALETTE },
  motion: TERMINAL_MOTION,
  brandMark: BrandMark,
  appearanceSettings: lazy(() => import("./ColorSettings")),
  art: defaultArtKit,
  decor: () => import("./decor/Wordmark").then(({ Wordmark }) => ({ Wordmark })),
  portals: defaultPortalKit,
  previewArt: PreviewArt,
  phonePreviewArt: PhonePreviewArt,
  voiceContext: "session",
});
