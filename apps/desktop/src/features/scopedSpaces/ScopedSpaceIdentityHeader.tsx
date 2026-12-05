import type { CSSProperties } from "react";

import type { ScopedSpaceAvatarSummary } from "../../bridge/scopedSpacesBridge";

import { useSpaceBanner } from "./coverImages";
import { ScopedSpaceAvatarEditor } from "./ScopedSpaceAvatarEditor";
import { ScopedSpaceNameField } from "./ScopedSpaceNameField";

/**
 * The head of Space settings for a `manage_space` holder: the Space's icon as the hero (change and
 * remove on one small menu over its corner, the existing crop dialog behind it) and its name as an
 * inline title beside it, the Space's banner behind them when it has one, as the profile preview
 * card draws a cover. The rows below stay compact. Every action is the existing editor's own, so
 * validation, confirmations and permissions are unchanged.
 */
export function ScopedSpaceIdentityHeader({ spaceId, spaceName, avatar }: {
  spaceId: string;
  spaceName: string;
  avatar: ScopedSpaceAvatarSummary | null;
}) {
  const banner = useSpaceBanner(spaceId);
  const cover = banner.url !== null;
  const style = cover
    ? ({ "--space-identity-cover": `url("${banner.url}")`, "--space-identity-focus": banner.objectPosition } as CSSProperties)
    : undefined;
  return (
    <div data-scope="space-identity" data-part="root" data-cover={cover ? "" : undefined} style={style}
      className="hub-has-scope hub-scope-space-identity hub-has-part hub-part-root"
    >
      {cover && <span data-scope="space-identity" data-part="cover" aria-hidden="true"
        className="hub-has-scope hub-scope-space-identity hub-has-part hub-part-cover" />}
      <div data-scope="space-identity" data-part="hero"
        className="hub-has-scope hub-scope-space-identity hub-has-part hub-part-hero"
      >
        <ScopedSpaceAvatarEditor spaceId={spaceId} spaceName={spaceName} avatar={avatar} layout="hero" />
        <ScopedSpaceNameField spaceId={spaceId} spaceName={spaceName} variant="title" />
      </div>
    </div>
  );
}
