import { useI18n } from "../../i18n/I18nProvider";

/**
 * SEC-1: one quiet line above a channel's composer when the local account
 * lacks `manage_channels` and the channel has stayed exposed to a removed
 * member for more than ten minutes. It is information, not a warning: sends
 * are not held.
 */
export function ScopedRemovedMemberNotice({ shown }: { shown: boolean }) {
  const { messages } = useI18n();
  if (!shown) return null;
  return (
    <p
      data-scope="space-channel"
      data-part="removed-member-notice"
      data-type="caption"
      role="status"
      className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-removed-member-notice"
    >
      {messages.scopedSpaces.removedMemberMayRead}
    </p>
  );
}
