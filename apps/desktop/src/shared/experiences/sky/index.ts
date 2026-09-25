// Open Sky pack manifest (design-system 2.6 and 4.1). Scaffolded with the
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

export const skyPack = definePack({
  id: "sky",
  looks: ["sky-light", "sky-dark"] as const,
  palettes: { "sky-light": DEFAULT_PACK_PALETTE, "sky-dark": DEFAULT_PACK_PALETTE },
  motion: {
    springs: {
      snappy: { stiffness: 380, damping: 24, mass: 1 },
      standard: { stiffness: 380, damping: 24, mass: 1 },
      gentle: { stiffness: 260, damping: 28, mass: 1 },
    },
    quantize: null,
    press: { scale: 0.96, shift: 0 },
  },
  art: defaultArtKit,
  decor: defaultDecorKit,
  portals: defaultPortalKit,
  previewArt: PreviewArt,
});
