// The app logo's quiet sync state on the desktop header: no mark while idle, a ring while
// syncing, a dot for a real problem. Hovering the mark previews the status, a click pins it.
// The phone's logo and sheet live in `mobile/MobileSyncStatusLogo.tsx`.
import type { ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { SyncStatusPopover } from "./SyncStatusPopover";
import { useSyncLogo } from "./useSyncStatus";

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
