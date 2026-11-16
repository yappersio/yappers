// The app logo's quiet sync state: no mark while idle, a ring while syncing,
// a dot for a real problem. Hovering the mark previews the status on desktop,
// a click pins it; on a phone a tap opens the same rows as a sheet.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import { BrandBird, HEADER_MARK_PX } from "../../shared/ui/brand/BrandBird";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { SyncStatusPopover, SyncStatusSheet } from "./SyncStatusPopover";
import { syncLogoState } from "./syncStatusModel";
import { startSyncStatus, syncStatusStore } from "./syncStatusStore";

function useSyncLogo(accountId: string) {
  useEffect(() => startSyncStatus(accountId), [accountId]);
  const status = useStore(syncStatusStore, (state) =>
    state.accountId === accountId ? state.status : null);
  const failed = useStore(syncStatusStore, (state) =>
    state.accountId === accountId ? state.failed : false);
  return syncLogoState(status, failed);
}

/** The desktop header's logo: a trigger over the mark's fixed box, out of the header's flow. */
export function SyncStatusLogo({ accountId, children }: {
  accountId: string;
  children: ReactNode;
}) {
  const { messages } = useI18n();
  const state = useSyncLogo(accountId);
  return (
    <span className="hub-sync-logo" data-sync-state={state}>
      {children}
      <SyncStatusPopover accountId={accountId} trigger={{
        render: (props) => (
          <button {...props} className="hub-sync-logo-trigger" data-sync-logo-trigger=""
            aria-label={messages.syncStatus.label} />
        ),
      }} />
    </span>
  );
}

/** The phone header's logo button: a tap opens the status sheet. */
export function SyncStatusMobileLogo({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const state = useSyncLogo(accountId);
  return (
    <>
      <HubIconButton
        ref={trigger}
        label={messages.syncStatus.label}
        icon={<span className="hub-sync-logo-mark" data-sync-state={state}><BrandBird size={HEADER_MARK_PX} /></span>}
        className="mobile-header-logo"
        data-sync-logo-trigger=""
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen(true)}
      />
      <SyncStatusSheet accountId={accountId} open={open} onClose={() => setOpen(false)}
        opener={trigger.current} />
    </>
  );
}
