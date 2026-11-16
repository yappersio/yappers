// The same sync status on the shared popover (desktop) and the phone's sheet.
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubPopover, type HubPopoverTrigger } from "../../shared/ui/primitive/HubPopover";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { MobileSelectionSheet } from "../../mobile/MobileSelectionSheet";
import { refreshSyncStatus, syncStatusStore } from "./syncStatusStore";
import { SyncStatusContent } from "./SyncStatusContent";

function useAccountStatus(accountId: string) {
  const status = useStore(syncStatusStore, (state) =>
    state.accountId === accountId ? state.status : null);
  const failed = useStore(syncStatusStore, (state) =>
    state.accountId === accountId ? state.failed : false);
  return { status, failed };
}

function SyncStatusBody({ accountId, failed, onClose }: {
  accountId: string;
  failed: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.syncStatus;
  const { status } = useAccountStatus(accountId);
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

/** The desktop popover: hover previews it, a click pins it, Escape or an outside press closes it. */
export function SyncStatusPopover({ accountId, trigger }: {
  accountId: string;
  trigger: HubPopoverTrigger;
}) {
  const { messages } = useI18n();
  const text = messages.syncStatus;
  const { failed } = useAccountStatus(accountId);
  return (
    <HubPopover
      label={text.label}
      trigger={trigger}
      hoverPreview
      size="md"
      title={text.title}
      closeLabel={messages.common.close}
      renderContent={({ close }) => (
        <SyncStatusBody accountId={accountId} failed={failed} onClose={() => close()} />
      )}
    />
  );
}

/** The phone's sheet, opened by a tap on the logo. */
export function SyncStatusSheet({ accountId, open, onClose, opener }: {
  accountId: string;
  open: boolean;
  onClose(): void;
  opener: HTMLElement | null;
}) {
  const { messages } = useI18n();
  const text = messages.syncStatus;
  const { failed } = useAccountStatus(accountId);
  return (
    <>
      {open && (
        <MobileSelectionSheet id="sync-status-sheet" label={text.title} opener={opener} onClose={onClose}>
          <div className="mobile-menu-viewport" data-scope="sync-status" data-part="sheet">
            <SyncStatusBody accountId={accountId} failed={failed} onClose={onClose} />
          </div>
        </MobileSelectionSheet>
      )}
    </>
  );
}
