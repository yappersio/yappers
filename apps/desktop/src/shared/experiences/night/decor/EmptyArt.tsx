// Night Transit empty-state art (design-system 11.8): the pack's transit
// motif for the kind, drawn by `renderEmpty` into a cached `blob:` image in
// the reserved box. No words: the empty state's own title says them.

import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { EmptyArtKind } from "../../../theme/decorSlots";
import { pictureKey } from "../../../ui/art/artCache";
import { svgUrl } from "../../../ui/art/artRaster";
import { EMPTY_ART_PX } from "../../../ui/art/emptyArtKinds";
import { pictureUrls } from "../../../ui/art/useAvatarArt";
import { renderEmpty } from "../art/renderEmpty";

export function EmptyArt({ kind, size }: { kind: EmptyArtKind; size: "inline" | "panel" | "page" }) {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const px = EMPTY_ART_PX[size];
  const url = pictureUrls.get(pictureKey(look, "empty", kind, px), () => svgUrl(renderEmpty(kind, look, size)));
  return (
    <span aria-hidden="true" data-scope="empty-art" data-part="root" data-kind={kind} data-size={size}
      className="hub-has-scope hub-scope-empty-art hub-has-part hub-part-root"
    >
      <img data-scope="empty-art" data-part="image" data-decor="" src={url} alt="" width={px} height={px} draggable={false}
        className="hub-has-scope hub-scope-empty-art hub-has-part hub-part-image"
      />
    </span>
  );
}
