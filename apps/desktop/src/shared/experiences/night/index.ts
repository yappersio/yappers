// Night Transit pack manifest (design-system 2.6 and 4.2). Scaffolded with the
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

export const nightPack = definePack({
  id: "night",
  looks: ["night-dark"] as const,
  palettes: { "night-dark": DEFAULT_PACK_PALETTE },
  motion: {
    springs: {
      snappy: { stiffness: 520, damping: 24, mass: 1 },
      standard: { stiffness: 520, damping: 24, mass: 1 },
      gentle: { stiffness: 380, damping: 36, mass: 1 },
    },
    quantize: null,
    press: { scale: 1, shift: 0 },
  },
  art: defaultArtKit,
  decor: defaultDecorKit,
  portals: defaultPortalKit,
  previewArt: PreviewArt,
});
