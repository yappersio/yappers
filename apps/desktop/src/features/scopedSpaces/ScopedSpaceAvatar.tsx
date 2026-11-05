import type { ScopedSpaceAvatarSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar, type HubAvatarSize } from "../../shared/ui/primitive/HubAvatar";

import { useSpaceImage } from "./spaceImages";

/**
 * A Space's avatar, or its initial-letter fallback while none is loaded (ADR 0055 plan slice
 * S7b2c, brief item 4). Reuses the shared `HubAvatar` primitive: the only Space-specific
 * behaviour is resolving `avatar` into a `blob:` URL through `useSpaceImage` (test round 1, T9),
 * which owns fetching it from a peer, retrying a failed fetch and revoking the URL, and which
 * every view of the same Space shares.
 */
export function ScopedSpaceAvatar({
  spaceId,
  name,
  avatar,
  size = "default",
}: {
  spaceId: string;
  name: string;
  avatar: ScopedSpaceAvatarSummary | null;
  size?: HubAvatarSize;
}) {
  const { messages } = useI18n();
  const { url } = useSpaceImage(spaceId, avatar);

  return (
    <HubAvatar
      className="scoped-space-avatar"
      label={messages.scopedSpaces.spaceAvatarLabel(name)}
      fallback={name}
      size={size}
      image={url}
    />
  );
}
