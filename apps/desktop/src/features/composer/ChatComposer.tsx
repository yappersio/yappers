import { Blocks, History, LayoutGrid } from "lucide-react";
import { useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubComposer, type HubComposerProps } from "../../shared/ui/composite/HubComposer";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { MyYappsList, MyYappsMenu } from "../webxdc/MyYappsMenu";
import { openWebxdcAdd, useWebxdcStore, type WebxdcChat } from "../webxdc/webxdcStore";

/** DM, group and Space composers share the picker and the cross-chat session history. */
export function ChatComposer({ yappChat, ...props }: Omit<HubComposerProps, "tools"> & { yappChat: WebxdcChat | null }) {
  const { messages } = useI18n();
  const text = messages.webxdc;
  const available = useWebxdcStore((state) => state.available);
  const accountId = useWebxdcStore((state) => state.accountId);
  const [historyOpen, setHistoryOpen] = useState(false);
  const chat = available && !props.readOnly ? yappChat : null;
  return (
    <>
      <HubComposer {...props} tools={chat === null ? undefined : {
        buttons: <>
          <HubIconButton label={text.yappsButton} icon={<Blocks aria-hidden="true" focusable={false} />}
            data-yapps-button="" onClick={() => openWebxdcAdd(chat)} />
          <MyYappsMenu />
        </>,
        items: [
          { id: "my-yapps", label: text.pickerMine, icon: <Blocks size={20} aria-hidden="true" />,
            onSelect: () => openWebxdcAdd(chat, { source: "mine" }) },
          { id: "yapp-catalog", label: text.yappCatalog, icon: <LayoutGrid size={20} aria-hidden="true" />,
            onSelect: () => openWebxdcAdd(chat, { source: "catalog" }) },
          { id: "recent-yapps", label: text.recentYapps, icon: <History size={20} aria-hidden="true" />,
            disabled: accountId === null, onSelect: () => setHistoryOpen(true) },
        ],
      }} />
      {historyOpen && chat !== null && accountId !== null && (
        <HubDialog open onClose={() => setHistoryOpen(false)} size="sm" title={text.recentYapps}
          closeLabel={messages.common.close}>
          <MyYappsList accountId={accountId} close={() => setHistoryOpen(false)} />
        </HubDialog>
      )}
    </>
  );
}
