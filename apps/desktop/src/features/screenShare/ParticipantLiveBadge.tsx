import { memo } from "react";

import { useI18n } from "../../i18n/I18nProvider";

import { LiveBadge } from "./LiveBadge";
import { useLiveBadgeMode, useShareHealthCause, useWatchHealthCause } from "./useScreenShare";

/**
 * The LIVE badge of a device that shares (T13, SS5), for the voice rows, tiles and lists to put by
 * the name: it follows what this device watches (`useLiveBadgeMode`), so watching one sharer
 * leaves the others one click away. This device's own share is a sign that says "You're sharing", and
 * someone the reader blocked is a plain sign with no Watch. The dot says how the stream is doing:
 * this device's own share (`useShareHealthCause`) and the one it watches (`useWatchHealthCause`);
 * any other badge knows nothing of the stream and keeps a plain dot. Only a row that is live mounts it, so
 * a row that is not does not follow the watch at all.
 */
export const ParticipantLiveBadge = memo(function ParticipantLiveBadge({
  accountId,
  deviceId,
  name,
  own,
  blocked,
  size,
  compact,
  onWatch,
}: {
  accountId: string;
  deviceId: string;
  name: string;
  /** This device shares: it is the reader's own stream. */
  own: boolean;
  blocked: boolean;
  size: "sm" | "md";
  compact?: boolean;
  onWatch?(): void;
}) {
  const { messages } = useI18n();
  const mode = useLiveBadgeMode({ accountId, deviceId }, { own, blocked });
  const shareCause = useShareHealthCause();
  const watchCause = useWatchHealthCause();
  const healthCause = mode === "watching" ? watchCause : own ? shareCause : undefined;
  return (
    <LiveBadge
      name={name}
      label={own ? messages.screenShare.youAreSharing : undefined}
      mode={mode}
      healthCause={healthCause}
      size={size}
      compact={compact}
      onWatch={onWatch}
    />
  );
});
