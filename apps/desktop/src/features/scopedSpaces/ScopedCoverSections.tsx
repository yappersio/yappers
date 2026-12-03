import type { ScopedCoverSummary } from "../../bridge/scopedCoverBridge";

import { useCoverImage, useSpaceBannerSummary } from "./coverImages";
import { ScopedCoverEditor } from "./ScopedCoverEditor";
import {
  clearScopedChannelCoverAction,
  clearScopedSpaceBannerAction,
  setScopedChannelCoverAction,
  setScopedSpaceBannerAction,
} from "./scopedCoverActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * The Space banner in the Space's settings, for whoever may set the Space's icon (`manage_space`):
 * the banner as the Space list holds it, which a save refetches.
 */
export function ScopedSpaceBannerEditor({ spaceId }: { spaceId: string }) {
  const banner = useSpaceBannerSummary(spaceId);
  const image = useCoverImage(spaceId, null, banner);
  return (
    <ScopedCoverEditor
      kind="banner"
      cover={banner}
      image={image}
      toastKey={`space-banner:${spaceId}`}
      onSave={(write) => setScopedSpaceBannerAction(scopedSpaceQueryStore, spaceId, write)}
      onClear={() => clearScopedSpaceBannerAction(scopedSpaceQueryStore, spaceId)}
    />
  );
}

/**
 * A channel's Cover section in its settings, for an account holding `manage_channels`: `cover` is
 * the channel's cover from the Space's channel list, which a save refetches. The settings panel
 * keys it by channel, so nothing pending for one channel is shown for the next.
 */
export function ScopedChannelCoverSection({ spaceId, channelId, cover }: {
  spaceId: string;
  channelId: string;
  cover: ScopedCoverSummary | null;
}) {
  const image = useCoverImage(spaceId, channelId, cover);
  return (
    <ScopedCoverEditor
      kind="cover"
      cover={cover}
      image={image}
      toastKey={`channel-cover:${spaceId}:${channelId}`}
      onSave={(write) => setScopedChannelCoverAction(scopedSpaceQueryStore, spaceId, channelId, write)}
      onClear={() => clearScopedChannelCoverAction(scopedSpaceQueryStore, spaceId, channelId)}
    />
  );
}
