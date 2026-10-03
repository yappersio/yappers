import { useSpaceIconUrl } from "./spaceImages";

/**
 * A Space's uploaded icon in front of its name in the Space header (test round 1, T9): a small
 * square in the look's avatar shape, drawn only once the Space has an icon and it is loaded, so a
 * Space without one keeps its look's header exactly as designed. It reads the icon from the Space
 * list itself, so a header needs only the Space's id.
 */
export function SpaceHeaderIcon({ spaceId }: { spaceId: string }) {
  const url = useSpaceIconUrl(spaceId);
  if (url === null) return null;
  return (
    <img
      data-scope="space-header"
      data-part="icon"
      src={url}
      alt=""
      draggable={false}
      decoding="async"
      className="hub-has-scope hub-scope-space-header hub-has-part hub-part-icon"
    />
  );
}
