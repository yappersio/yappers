// Add app (note 33, S4; round B): the same Yapp picker Create channel uses, inside one dialog.
// Picking a Yapp sends it into the conversation or pins it into the app room; a catalog choice is
// remembered as its source, a file or catalog app is kept in My Yapps as well. The catalog is never
// fetched before the person asks for it, and the GitHub notice comes first for an account that has
// not answered it. Catalog icons are never loaded: the window's policy keeps remote images out, so
// every app shows the same local mark. A Yapp that declares setup fields (ADR 0069) shows its form
// first; the values go out with it as the sender's first update.

import { useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import { webxdcBundleSetup, type YappSetupField, type YappSetupValues } from "../../bridge/yappSetupBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubButton } from "../../shared/ui/primitive/HubButton";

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
import { YappSetupForm } from "./YappSetupForm";
import { initialSetupDraft, setupValues, type YappSetupDraft } from "./yappSetup";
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
export async function sendApp(
  chat: WebxdcChat,
  fileName: string,
  bundle: Uint8Array,
  pin: WebxdcPinOptions,
  setup: YappSetupValues | null,
): Promise<string | null> {
  if (chat.kind === "dm") {
    const instance = await webxdcSendInstance(chat.peerAccountId, fileName, bundle, setup);
    await refreshWebxdcInstances(chat.peerAccountId);
    return instance;
  }
  if (chat.kind === "room") {
    await webxdcSetChannelApp(chat.roomId, chat.channelId, fileName, bundle, pin, setup);
    await refreshAppRoom(chat.roomId, chat.channelId);
    return webxdcStore.getState().appRooms.get(appRoomKey(chat.roomId, chat.channelId))?.pin?.instance ?? null;
  }
  const operationId = await webxdcSendChannelInstance(chat.roomId, chat.channelId, fileName, bundle, setup);
  const app = await refreshChannelApp(chat.roomId, chat.channelId, operationId);
  return app?.instance ?? null;
}

/** Sends a picked app and remembers the signed catalog source of a catalog pick. */
export async function sendAppWithCatalog(
  chat: WebxdcChat,
  fileName: string,
  bundle: Uint8Array,
  pin: WebxdcPinOptions,
  setup: YappSetupValues | null,
  catalog: YappPick["catalog"],
): Promise<string | null> {
  const instance = await sendApp(chat, fileName, bundle, pin, setup);
  if (instance !== null && catalog !== null) rememberCatalogSource(instance, catalog);
  return instance;
}

/** A picked Yapp waiting for its setup values. */
interface PendingSetup {
  pick: YappPick;
  fields: YappSetupField[];
  draft: YappSetupDraft;
}

export function WebxdcAddDialog() {
  const chat = useWebxdcStore((state) => state.addTo);
  const opening = useWebxdcStore((state) => state.addOpening);
  return chat === null ? null : <AddDialog key={opening} target={chat} opening={opening} />;
}

/** One opening of Add app: closing it, or opening it for another chat, ends what it was preparing. */
function AddDialog({ target, opening }: { target: WebxdcChat; opening: number }) {
  const { messages, locale } = useI18n();
  const text = messages.webxdc;
  const source = useWebxdcStore((state) => state.addSource);
  const pin = useWebxdcStore((state) => state.addPin);
  const accountId = useWebxdcStore((state) => state.accountId);
  const [busy, setBusy] = useState(false);
  const [selected, setSelected] = useState<YappPick | null>(null);
  const [setup, setSetup] = useState<PendingSetup | null>(null);
  const [error, setError] = useState<string | null>(null);
  const current = () => {
    const state = webxdcStore.getState();
    return state.addTo !== null && state.addOpening === opening;
  };

  function close() {
    if (current()) closeWebxdcAdd();
  }

  async function send(picked: YappPick, values: YappSetupValues | null) {
    setBusy(true);
    setError(null);
    try {
      await sendAppWithCatalog(target, picked.fileName, picked.bytes, pin, values, picked.catalog);
      toast.show({ tone: "positive", title: text.pickerSent(picked.name) });
      close();
    } catch (failure) {
      if (values === null) throw failure;
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  async function pick(picked: YappPick) {
    setSelected(picked);
    const fields = await webxdcBundleSetup(picked.bytes);
    if (!current()) return;
    if (fields.length === 0) {
      await send(picked, null);
      return;
    }
    setSetup({ pick: picked, fields, draft: initialSetupDraft(fields) });
  }

  if (setup !== null) {
    const values = setupValues(setup.fields, setup.draft, text);
    return (
      <HubDialog open onClose={close} size="sm" title={text.setupTitle(setup.pick.name)} titleWrap
        closeLabel={messages.common.close} dismissLocked={busy} busy={busy}
        feedback={error === null ? null : (
          <p data-scope="dialog" data-part="feedback-notice" data-tone="danger" role="alert"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
          >
            {error}
          </p>
        )}
        footer={
          <>
            <HubButton variant="ghost" disabled={busy} onClick={() => { setSetup(null); setError(null); }}>
              {text.setupBack}
            </HubButton>
            <HubButton variant="primary" disabled={values === null} state={busy ? "busy" : "idle"}
              onClick={() => { if (values !== null) void send(setup.pick, values); }}
            >
              {text.setupSend}
            </HubButton>
          </>
        }
      >
        <YappSetupForm fields={setup.fields} draft={setup.draft} disabled={busy}
          onChange={(draft) => setSetup({ ...setup, draft })} />
      </HubDialog>
    );
  }

  const title = target.kind === "room" ? text.roomSetTitle(target.name) : text.yappsButton;
  return (
    <HubDialog open onClose={close} size="sm" title={title} titleWrap closeLabel={messages.common.close}
      dismissLocked={busy} busy={busy} feedback={null}
    >
      <YappPicker source={source} selected={selected} busy={busy} onPick={pick} addLabel={text.catalogAdd}
        recent={target.kind === "room" || accountId === null ? null : { accountId, close }} />
    </HubDialog>
  );
}
