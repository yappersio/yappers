// Aperture pack manifest (design-system 2.6 and 4.3). Scaffolded with the
// default kits and the motion profile of design-system 3.7; the pack
// replaces the defaults with its own palettes, art, decor and portals.

import { PreviewArt } from "../../theme/decor-defaults/PreviewArt";
import {
  DEFAULT_PACK_PALETTE,
  defaultArtKit,
  defaultDecorKit,
  defaultPortalKit,
  definePack,
} from "../../theme/themePack";

export const lensPack = definePack({
  id: "lens",
  looks: ["lens-light", "lens-dark"] as const,
  palettes: { "lens-light": DEFAULT_PACK_PALETTE, "lens-dark": DEFAULT_PACK_PALETTE },
  motion: {
    springs: {
      snappy: { stiffness: 380, damping: 30, mass: 1 },
      standard: { stiffness: 380, damping: 30, mass: 1 },
      gentle: { stiffness: 300, damping: 30, mass: 1 },
    },
    quantize: null,
    press: { scale: 0.94, shift: 0 },
  },
  art: defaultArtKit,
  decor: defaultDecorKit,
  portals: defaultPortalKit,
  previewArt: PreviewArt,
});
