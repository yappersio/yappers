// Relay pack manifest (design-system 2.6 and 4.6). Scaffolded with the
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

export const relayPack = definePack({
  id: "relay",
  looks: ["relay-dark"] as const,
  palettes: { "relay-dark": DEFAULT_PACK_PALETTE },
  motion: {
    springs: {
      snappy: { stiffness: 520, damping: 40, mass: 1 },
      standard: { stiffness: 520, damping: 40, mass: 1 },
      gentle: { stiffness: 300, damping: 32, mass: 1 },
    },
    quantize: null,
    press: { scale: 1, shift: 1 },
  },
  art: defaultArtKit,
  decor: defaultDecorKit,
  portals: defaultPortalKit,
  previewArt: PreviewArt,
});
