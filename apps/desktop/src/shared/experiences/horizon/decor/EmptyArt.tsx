// Horizon's empty-state art (design-system 11.8): the pack's `renderEmpty`
// motif for the kind, as a cached `blob:` URL in an image that fills the
// reserved box. The box stays while the art kit loads, so nothing moves.

import { useStore } from "zustand";

import type { EmptyArtKind } from "../../../theme/decorSlots";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { pictureKey } from "../../../ui/art/artCache";
import { svgUrl } from "../../../ui/art/artRaster";
import { EMPTY_ART_PX } from "../../../ui/art/emptyArtKinds";
import { pictureUrls, useActiveArtKit } from "../../../ui/art/useAvatarArt";

export function EmptyArt({ kind, size }: { kind: EmptyArtKind; size: "inline" | "panel" | "page" }) {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const kit = useActiveArtKit();
  const url =
    kit === null
      ? null
      : pictureUrls.get(pictureKey(look, "empty", kind, EMPTY_ART_PX[size]), () =>
          svgUrl(kit.renderEmpty(kind, look, size)),
        );
  return (
    <span aria-hidden="true" data-scope="empty-art" data-part="root" data-kind={kind} data-size={size}
      className="hub-has-scope hub-scope-empty-art hub-has-part hub-part-root"
    >
      {url !== null && (
        <img
          data-scope="empty-art"
          data-part="image"
          data-decor=""
          src={url}
          alt=""
          draggable={false}
          decoding="async"
          className="hub-has-scope hub-scope-empty-art hub-has-part hub-part-image"
        />
      )}
    </span>
  );
}
