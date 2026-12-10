import { useI18n } from "../../i18n/I18nProvider";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";

/**
 * Beside your own message that came back from a friend's copy after a restore. That copy is not
 * author-verified, so an edit you made later may be missing: the tooltip says so. A friend's own
 * messages need no marker, the copy is their text.
 */
export function FriendCopyMarker({ friendName }: { friendName: string }) {
  const share = useI18n().messages.messages.historyShare;
  return (
    <HubTooltip kind="description" content={share.restoredTip(friendName)}>
      <span tabIndex={0} data-friend-copy-marker="">{share.restoredMarker(friendName)}</span>
    </HubTooltip>
  );
}
