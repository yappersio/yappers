import { useRef, useState } from "react";
import { useSpaceAvatarSummary, useSpaceImage } from "./spaceImages";

/** The existing scene stays below this layer until the current photo actually decodes. */
export function SpaceHeaderPhoto({ spaceId }: { spaceId: string }) {
  const avatar = useSpaceAvatarSummary(spaceId);
  const image = useSpaceImage(spaceId, avatar);
  const [loaded, setLoaded] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const source = avatar !== null && image.status === "ready" ? image.url : null;
  const identity = JSON.stringify([spaceId, avatar?.operationId, source]);
  const latest = useRef(identity);
  latest.current = identity;
  if (source === null || failed === identity) return null;
  return <span data-scope="space-header" data-part="photo-layer" aria-hidden="true"
    data-ready={loaded === identity ? "" : undefined}
    className="hub-has-scope hub-scope-space-header hub-has-part hub-part-photo-layer"
  >
    <img key={identity} data-scope="space-header" data-part="photo" src={source} alt=""
      draggable={false} decoding="async"
      onLoad={() => { if (latest.current === identity) setLoaded(identity); }}
      onError={() => { if (latest.current === identity) setFailed(identity); }}
      className="hub-has-scope hub-scope-space-header hub-has-part hub-part-photo"
    />
  </span>;
}
