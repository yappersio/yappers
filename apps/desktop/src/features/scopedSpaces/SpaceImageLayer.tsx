import { useSpaceIconUrl } from "./spaceImages";

/**
 * A Space's icon as a layer over its tile (test round 1, T9): the switcher's window, lens or door
 * and the Space header's mark draw their generated place or code, and this covers it with the
 * uploaded icon once one is loaded -- nothing while the Space has none, or while it is still
 * being fetched, so the tile is never empty. The tile clips it (`overflow: hidden` and its own
 * radius); the layer fills the tile (`styles/features/photos.css`). It reads the Space's icon from
 * the Space list itself, so a caller needs only the Space's id.
 */
export function SpaceImageLayer({ spaceId }: { spaceId: string }) {
  const url = useSpaceIconUrl(spaceId);
  if (url === null) return null;
  return (
    <img
      data-scope="space-image"
      data-part="image"
      src={url}
      alt=""
      draggable={false}
      decoding="async"
      className="hub-has-scope hub-scope-space-image hub-has-part hub-part-image"
    />
  );
}
