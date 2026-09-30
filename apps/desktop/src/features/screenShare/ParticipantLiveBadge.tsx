import { memo } from "react";

import { useI18n } from "../../i18n/I18nProvider";

import { LiveBadge } from "./LiveBadge";
import { useLiveBadgeMode } from "./useScreenShare";

/**
 * The LIVE badge of a device that shares (T13, SS5), for the voice rows, tiles and lists to put by
 * the name: it follows what this device watches (`useLiveBadgeMode`), so watching one sharer
 * leaves the others one click away. This device's own share is a sign that says "You're live", and
 * someone the reader blocked is a plain sign with no Watch. Only a row that is live mounts it, so
 * a row that is not does not follow the watch at all.
 */
export const ParticipantLiveBadge = memo(function ParticipantLiveBadge({
  accountId,
  deviceId,
  name,
  own,
  blocked,
  size,
  onWatch,
}: {
  accountId: string;
  deviceId: string;
  name: string;
  /** This device shares: it is the reader's own stream. */
  own: boolean;
  blocked: boolean;
  size: "sm" | "md";
  onWatch?(): void;
}) {
  const { messages } = useI18n();
  const mode = useLiveBadgeMode({ accountId, deviceId }, { own, blocked });
  return (
    <LiveBadge
      name={name}
      label={own ? messages.screenShare.youAreLive : undefined}
      mode={mode}
      size={size}
      onWatch={onWatch}
    />
  );
});
