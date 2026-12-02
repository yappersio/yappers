// Add app (note 33, S4; round B): the same Yapp picker Create channel uses, inside one dialog.
// Picking a Yapp sends it into the conversation or pins it into the app room; a catalog choice is
// remembered as its source, a file or catalog app is kept in My Yapps as well. The catalog is never
// fetched before the person asks for it, and the GitHub notice comes first for an account that has
// not answered it. Catalog icons are never loaded: the window's policy keeps remote images out, so
// every app shows the same local mark.

import { useState } from "react";

import {
  webxdcSendChannelInstance,
  webxdcSendInstance,
  webxdcSetChannelApp,
} from "../../bridge/webxdcBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { rememberCatalogSource } from "./catalogSources";
import { YappPicker } from "./YappPicker";
import type { YappPick } from "./useYappPicker";
import {
  appRoomKey,
  closeWebxdcAdd,
  refreshAppRoom,
  refreshChannelApp,
  refreshWebxdcInstances,
  useWebxdcStore,
  webxdcStore,
  type WebxdcChat,
  type WebxdcPinOptions,
} from "./webxdcStore";

/**
 * Send `bundle` into `chat` as a new app: a DM instance, a channel message that starts one (S5),
 * or an app room's pinned app (S6; `pin` says whether it keeps the room's data). Answers the
 * instance's catalog key, the id App info and the trust card's catalog badge read.
 */
async function sendApp(chat: WebxdcChat, fileName: string, bundle: Uint8Array, pin: WebxdcPinOptions): Promise<string | null> {
  if (chat.kind === "dm") {
    const instance = await webxdcSendInstance(chat.peerAccountId, fileName, bundle);
    await refreshWebxdcInstances(chat.peerAccountId);
    return instance;
  }
  if (chat.kind === "room") {
    await webxdcSetChannelApp(chat.roomId, chat.channelId, fileName, bundle, pin);
    await refreshAppRoom(chat.roomId, chat.channelId);
    return webxdcStore.getState().appRooms.get(appRoomKey(chat.roomId, chat.channelId))?.pin?.instance ?? null;
  }
  const operationId = await webxdcSendChannelInstance(chat.roomId, chat.channelId, fileName, bundle);
  const app = await refreshChannelApp(chat.roomId, chat.channelId, operationId);
  return app?.instance ?? null;
}

export function WebxdcAddDialog() {
  const { messages } = useI18n();
  const text = messages.webxdc;
  const chat = useWebxdcStore((state) => state.addTo);
  const pin = useWebxdcStore((state) => state.addPin);
  const [busy, setBusy] = useState(false);
  const [selected, setSelected] = useState<YappPick | null>(null);
  if (chat === null) return null;
  const target = chat;

  function close() {
    setSelected(null);
    closeWebxdcAdd();
  }

  async function pick(picked: YappPick) {
    setSelected(picked);
    setBusy(true);
    try {
      const instance = await sendApp(target, picked.fileName, picked.bytes, pin);
      if (instance !== null && picked.catalog !== null) rememberCatalogSource(instance, picked.catalog);
      toast.show({ tone: "positive", title: text.pickerSent(picked.name) });
      close();
    } finally {
      setBusy(false);
    }
  }

  const title = target.kind === "room" ? text.roomSetTitle(target.name) : text.yappsButton;
  return (
    <HubDialog open onClose={close} size="sm" title={title} titleWrap closeLabel={messages.common.close}
      dismissLocked={busy} busy={busy} feedback={null}
    >
      <YappPicker selected={selected} busy={busy} onPick={pick} addLabel={text.catalogAdd} />
    </HubDialog>
  );
}
