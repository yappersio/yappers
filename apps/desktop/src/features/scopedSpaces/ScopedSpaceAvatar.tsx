import type { ScopedSpaceAvatarSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";

import { useScopedSpaceAvatarUrl } from "./scopedSpaceAvatarSession";

/**
 * A Space's avatar, or its initial-letter fallback while none is loaded yet
 * (ADR 0055 plan slice S7b2c, brief item 4). Reuses the shared `HubAvatar`
 * primitive rather than a bespoke image element: the only Space-specific
 * behavior here is resolving `avatar` into a `blob:` object URL through
 * `useScopedSpaceAvatarUrl`, which also owns fetching and revoking it.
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
  size?: "compact" | "default" | "large";
}) {
  const { messages } = useI18n();
  const snapshot = useScopedSpaceAvatarUrl(spaceId, avatar);

  return (
    <HubAvatar
      className="scoped-space-avatar"
      label={messages.scopedSpaces.spaceAvatarLabel(name)}
      fallback={name}
      size={size}
      icon={snapshot.status === "ready" ? <img src={snapshot.url} alt="" /> : undefined}
    />
  );
}
