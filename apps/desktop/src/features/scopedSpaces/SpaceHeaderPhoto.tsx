import { useRef, useState } from "react";
import { useSpaceBanner } from "./coverImages";
import { useSpaceAvatarSummary, useSpaceImage } from "./spaceImages";

/**
 * One decoded picture over the look's art; it fades in once the browser decoded it, and a
 * picture that fails to decode draws nothing. `onReady` tells the parent when it is on screen.
 */
function PhotoLayer({ identity, source, kind, position, onReady }: {
  identity: string;
  source: string;
  kind: "avatar" | "banner";
  position?: string;
  onReady?(ready: boolean): void;
}) {
  const [loaded, setLoaded] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const latest = useRef(identity);
  latest.current = identity;
  if (failed === identity) return null;
  return <span data-scope="space-header" data-part="photo-layer" data-kind={kind} aria-hidden="true"
    data-ready={loaded === identity ? "" : undefined}
    className="hub-has-scope hub-scope-space-header hub-has-part hub-part-photo-layer"
  >
    <img key={identity} data-scope="space-header" data-part="photo" src={source} alt=""
      draggable={false} decoding="async"
      style={position === undefined ? undefined : { objectPosition: position }}
      onLoad={() => { if (latest.current === identity) { setLoaded(identity); onReady?.(true); } }}
      onError={() => { if (latest.current === identity) { setFailed(identity); onReady?.(false); } }}
      className="hub-has-scope hub-scope-space-header hub-has-part hub-part-photo"
    />
  </span>;
}

/**
 * The Space's picture over the look's own art, never before it decodes: its banner when it has one
 * (kept in view at its focal point), otherwise its icon. The banner takes the icon's place once it
 * is on screen; until then, and when it cannot be shown, the icon stays.
 */
export function SpaceHeaderPhoto({ spaceId }: { spaceId: string }) {
  const avatar = useSpaceAvatarSummary(spaceId);
  const image = useSpaceImage(spaceId, avatar);
  const banner = useSpaceBanner(spaceId);
  const [bannerReady, setBannerReady] = useState<string | null>(null);
  const avatarSource = avatar !== null && image.status === "ready" ? image.url : null;
  const bannerIdentity = banner.url === null ? null : JSON.stringify([spaceId, "banner", banner.operationId, banner.url]);
  const showBanner = bannerIdentity !== null && bannerReady === bannerIdentity;
  return <>
    {avatarSource !== null && !showBanner && (
      <PhotoLayer identity={JSON.stringify([spaceId, avatar?.operationId, avatarSource])}
        source={avatarSource} kind="avatar" />
    )}
    {banner.url !== null && bannerIdentity !== null && (
      <PhotoLayer identity={bannerIdentity} source={banner.url} kind="banner" position={banner.objectPosition}
        onReady={(ready) => setBannerReady(ready ? bannerIdentity : null)} />
    )}
  </>;
}
