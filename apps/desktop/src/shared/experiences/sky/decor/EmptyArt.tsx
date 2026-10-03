// Open Sky's empty-state art (design-system 11.8): the pack's `renderEmpty`
// motif for the kind, as a cached `blob:` URL in an image that fills the
// reserved box. The box stays while the art kit loads, so nothing moves.

import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { EmptyArtKind } from "../../../theme/decorSlots";
import { pictureKey } from "../../../ui/art/artCache";
import { svgUrl } from "../../../ui/art/artRaster";
import { pictureUrls, useActiveArtKit } from "../../../ui/art/useAvatarArt";

const EMPTY_PX = { inline: 48, panel: 96, page: 200 } as const;

export function EmptyArt({ kind, size }: { kind: EmptyArtKind; size: "inline" | "panel" | "page" }) {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const kit = useActiveArtKit();
  const url =
    kit === null
      ? null
      : pictureUrls.get(pictureKey(look, "empty", kind, EMPTY_PX[size]), () => svgUrl(kit.renderEmpty(kind, look, size)));
  return (
    <span aria-hidden="true" data-scope="empty-art" data-part="root" data-kind={kind} data-size={size}
      className="hub-has-scope hub-scope-empty-art hub-has-part hub-part-root"
    >
      {url !== null && (
        <img data-scope="empty-art" data-part="image" data-decor="" src={url} alt="" draggable={false} decoding="async"
          className="hub-has-scope hub-scope-empty-art hub-has-part hub-part-image"
        />
      )}
    </span>
  );
}
