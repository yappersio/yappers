// The title bar's Downloads button (test 0.0.1 #12), right of the search: it shows once the
// account has a download and opens the shared Downloads window.
import { Download } from "lucide-react";
import { useRef } from "react";
import { useStore } from "zustand";

import { DownloadsWindow } from "../../features/downloads/DownloadsWindow";
import {
  closeDownloadsWindow,
  downloadsWindowStore,
  openDownloadsWindow,
  useListedDownloads,
} from "../../features/downloads/downloadsWindowStore";
import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";

export function HeaderDownloads({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const text = messages.downloads;
  const entries = useListedDownloads(accountId);
  const open = useStore(downloadsWindowStore, (state) => state.open);
  const trigger = useRef<HTMLButtonElement>(null);
  const running = entries.filter((entry) => entry.state === "running").length;
  return (
    <>
      {entries.length > 0 && (
        <HubIconButton
          ref={trigger}
          label={running > 0 ? `${text.title} (${running})` : text.title}
          icon={<Download size={16} />}
          data-shell-part="downloads"
          data-chrome="plain"
          data-running={running > 0 ? "" : undefined}
          aria-haspopup="dialog"
          aria-expanded={open}
          onClick={() => (open ? closeDownloadsWindow() : openDownloadsWindow())}
        />
      )}
      <DownloadsWindow accountId={accountId} trigger={trigger} />
    </>
  );
}
