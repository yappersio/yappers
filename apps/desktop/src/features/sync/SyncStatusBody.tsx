// The sync status rows, one presentation in the desktop popover and the phone's sheet: the
// status, a retry when it could not be read, a spinner until the first read lands.
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { refreshSyncStatus } from "./syncStatusStore";
import { SyncStatusContent } from "./SyncStatusContent";
import { useAccountSyncStatus } from "./useSyncStatus";

export function SyncStatusBody({ accountId, onClose }: {
  accountId: string;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.syncStatus;
  const { status, failed } = useAccountSyncStatus(accountId);
  if (status !== null) return <SyncStatusContent status={status} onClose={onClose} />;
  if (failed) {
    return (
      <div data-scope="sync-status" data-part="unavailable"
        className="hub-has-scope hub-scope-sync-status hub-has-part hub-part-unavailable">
        <span data-type="body">{text.unavailable}</span>
        <HubButton type="button" variant="quiet" size="sm" onClick={() => void refreshSyncStatus()}>
          {text.retry}
        </HubButton>
      </div>
    );
  }
  return <HubSpinner size={20} label={text.label} />;
}
