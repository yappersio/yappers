// The sync status on the desktop's shared popover; the phone's sheet lives in `mobile/`.
import { useI18n } from "../../i18n/I18nProvider";
import { HubPopover, type HubPopoverTrigger } from "../../shared/ui/primitive/HubPopover";
import { SyncStatusBody } from "./SyncStatusBody";

/** The desktop popover: hover previews it, a click pins it, Escape or an outside press closes it. */
export function SyncStatusPopover({ accountId, trigger }: {
  accountId: string;
  trigger: HubPopoverTrigger;
}) {
  const { messages } = useI18n();
  const text = messages.syncStatus;
  return (
    <HubPopover
      label={text.label}
      trigger={trigger}
      hoverPreview
      size="md"
      title={text.title}
      closeLabel={messages.common.close}
      renderContent={({ close }) => <SyncStatusBody accountId={accountId} onClose={() => close()} />}
    />
  );
}
