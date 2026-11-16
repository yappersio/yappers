// The phone header's logo: the bird with its quiet sync state; a tap opens the status rows
// (the same rows as the desktop popover) on the phone's selection sheet.
import { useRef, useState } from "react";

import { SyncStatusBody } from "../features/sync/SyncStatusBody";
import { useSyncLogo } from "../features/sync/useSyncStatus";
import { useI18n } from "../i18n/I18nProvider";
import { BrandBird, HEADER_MARK_PX } from "../shared/ui/brand/BrandBird";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { MobileSelectionSheet } from "./MobileSelectionSheet";

export function MobileSyncStatusLogo({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const text = messages.syncStatus;
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const state = useSyncLogo(accountId);
  return (
    <>
      <HubIconButton
        ref={trigger}
        label={text.label}
        icon={<span className="hub-sync-logo-mark" data-sync-state={state}><BrandBird size={HEADER_MARK_PX} /></span>}
        className="mobile-header-logo"
        data-sync-logo-trigger=""
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen(true)}
      />
      {open && (
        <MobileSelectionSheet id="sync-status-sheet" label={text.title} opener={trigger.current}
          onClose={() => setOpen(false)}>
          <div className="mobile-menu-viewport" data-scope="sync-status" data-part="sheet">
            <SyncStatusBody accountId={accountId} onClose={() => setOpen(false)} />
          </div>
        </MobileSelectionSheet>
      )}
    </>
  );
}
