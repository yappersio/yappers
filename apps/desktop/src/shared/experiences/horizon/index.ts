// Horizon pack manifest (design-system 2.6 and 4.4). Scaffolded with the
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

export const horizonPack = definePack({
  id: "horizon",
  looks: ["horizon-dark"] as const,
  palettes: { "horizon-dark": DEFAULT_PACK_PALETTE },
  motion: {
    springs: {
      snappy: { stiffness: 500, damping: 32, mass: 1 },
      standard: { stiffness: 500, damping: 32, mass: 1 },
      gentle: { stiffness: 320, damping: 26, mass: 1 },
    },
    quantize: null,
    press: { scale: 0.94, shift: 0 },
  },
  art: defaultArtKit,
  decor: defaultDecorKit,
  portals: defaultPortalKit,
  previewArt: PreviewArt,
});
