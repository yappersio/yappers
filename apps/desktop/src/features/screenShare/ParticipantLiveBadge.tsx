import { memo } from "react";

import { useI18n } from "../../i18n/I18nProvider";

import { LiveBadge } from "./LiveBadge";
import { liveBadgeMode, screenBadgeKey } from "./liveBadgeModel";
import { useMediaEntry, useMediaHealthCause, useShareHealthCause } from "./useScreenShare";

/**
 * The LIVE badge of a device that shares its screen (M6), for the voice rows, tiles and lists to
 * put by the name: it follows the screen subscription of this device (`liveBadgeModel.ts`), so
 * watching one sharer leaves the others one click away. This device's own share is a sign that
 * says "You're sharing", and someone the reader blocked is a plain sign with no Watch. The dot
 * says how the stream is doing: this device's own share (`useShareHealthCause`) and the screen it
 * watches (`useMediaHealthCause`); any other badge knows nothing of the stream and keeps a plain
 * dot. A camera's own mark comes from the announced camera stream, not this badge.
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
  const key = screenBadgeKey({ accountId, deviceId });
  const entry = useMediaEntry(key);
  const mode = liveBadgeMode(entry, { accountId, deviceId }, { own, blocked });
  const shareCause = useShareHealthCause();
  const watchCause = useMediaHealthCause(key);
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
