// Pixel City pack manifest (design-system 2.6 and 4.5). Scaffolded with the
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

export const pixelPack = definePack({
  id: "pixel",
  looks: ["pixel-light", "pixel-dark"] as const,
  palettes: { "pixel-light": DEFAULT_PACK_PALETTE, "pixel-dark": DEFAULT_PACK_PALETTE },
  motion: {
    springs: {
      snappy: { stiffness: 700, damping: 30, mass: 0.8 },
      standard: { stiffness: 700, damping: 30, mass: 0.8 },
      gentle: { stiffness: 420, damping: 36, mass: 1 },
    },
    quantize: { hover: 2, enter: 4 },
    press: { scale: 1, shift: 2 },
  },
  art: defaultArtKit,
  decor: defaultDecorKit,
  portals: defaultPortalKit,
  previewArt: PreviewArt,
});
