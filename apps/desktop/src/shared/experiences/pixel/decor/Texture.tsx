// Pixel City's textures (design-system 4.5.1 "Texture", 2.7): the static
// dither masks (the mockup's `--m25`, `--m50`, `--m75` tiles of 4 px dots)
// as a dither layer the skin fills; Pixel City draws no scanlines, grain or
// barcode. Decoration (`data-decor`, `aria-hidden`), hidden in forced
// colours.

import type { TextureProps } from "../../../theme/decorSlots";

export function Texture(props: TextureProps) {
  if (props.kind !== "dither") return null;
  return <span data-scope="texture" data-part="root" data-kind="dither" data-decor="" aria-hidden="true"
    className="hub-has-scope hub-scope-texture hub-has-part hub-part-root"
  />;
}
