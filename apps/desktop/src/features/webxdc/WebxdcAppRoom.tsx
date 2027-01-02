// A Space app room (note 33 section 2.1, S6): the channel opens straight into its app. The stage
// shows the app the room's pin names -- its version (the bundle hash) and who set it when -- with
// Start, which opens the runner pane as any app does (nothing starts on its own). An install_app
// holder sets the room's app, updates it keeping its data, or replaces it starting fresh (asked
// first).

import { UpdateYappersButton } from "../updates/UpdateYappersButton";
import { useEffect, type ReactNode } from "react";

import type { ScopedMessageAttachment } from "../../bridge/scopedMessageDto";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { WebxdcAppIcon } from "./WebxdcCard";
import { chatLayoutKey, setAppRoomHasChat } from "./webxdcLayout";
import { PendingReminderOpen } from "./PendingReminderOpen";
import { closeWebxdcRunner } from "./webxdcRunner";
import {
  appRoomInstance,
  appRoomKey,
  openWebxdcAdd,
  requestWebxdcOpen,
  retryAppRoom,
  useAppRoom,
  useWebxdcStore,
  type WebxdcChat,
} from "./webxdcStore";

function scope(part: string) {
  return {
    "data-scope": "webxdc-room",
    "data-part": part,
    className: `hub-has-scope hub-scope-webxdc-room hub-has-part hub-part-${part}`,
  } as const;
}

/** The version the room shows: the first eight hex digits of the pinned bundle's hash. */
export function appRoomVersion(bundleHash: string): string {
  return bundleHash.slice(0, 8);
}

export function WebxdcAppRoom({
  roomId,
  channelId,
  channelName,
  selfName,
  nameOf,
  version,
  chat: chatView,
}: {
  roomId: string;
  channelId: string;
  channelName: string;
  selfName: string;
  /** The display name of a member account, as the Space shows it. */
  nameOf(accountId: string): string;
  /** Moves whenever the channel's state does, so the room reads its pin again. */
  version: unknown;
  /** The room's own chat (#214), shown beside the running Yapp; `null` while it is off. */
  chat: ReactNode | null;
}) {
  const { messages, locale, localeTag } = useI18n();
  const text = messages.webxdc;
  const confirm = useConfirm();
  const room = useAppRoom(roomId, channelId, version);
  const failure = useWebxdcStore((state) => state.appRoomErrors.get(appRoomKey(roomId, channelId)));
  const available = useWebxdcStore((state) => state.available);
  const runner = useWebxdcStore((state) => state.runner);
  const chat: WebxdcChat = { kind: "room", roomId, channelId, name: channelName };
  // The pane offers the chat strip only while the room has a chat.
  const hasChat = chatView !== null;
  useEffect(() => {
    setAppRoomHasChat(chatLayoutKey(chat), hasChat);
  }, [chat.roomId, chat.channelId, hasChat]); // eslint-disable-line react-hooks/exhaustive-deps

  if (room === undefined && failure !== undefined) {
    return (
      <section {...scope("root")} data-state="failed" role="alert">
        <HubEmptyState art={<WebxdcAppIcon />} size="page" title={text.roomFailedTitle}
          description={commandErrorMessage(locale, failure)}
          actions={<HubButton variant="primary" onClick={() => retryAppRoom(roomId, channelId)}>{messages.common.retry}</HubButton>}
        />
      </section>
    );
  }
  if (room === undefined) {
    return <section {...scope("root")}><HubLoading size="panel" label={messages.common.loading} /></section>;
  }

  const pin = room.pin;
  const install = (resetState: boolean) => openWebxdcAdd(chat, { resetState });

  if (pin === null) {
    return (
      <section {...scope("root")} data-state="empty">
        <HubEmptyState
          art={<WebxdcAppIcon />}
          size="page"
          title={text.roomEmptyTitle}
          description={room.canInstall ? text.roomEmptyInstallerLine : text.roomEmptyLine}
          actions={room.canInstall ? (
            <HubButton variant="primary" disabled={available !== true} onClick={() => install(false)}>
              {text.roomSet}
            </HubButton>
          ) : undefined}
        />
      </section>
    );
  }

  const instance = appRoomInstance(roomId, channelId, room);
  const pinnedBy = nameOf(pin.pinnedBy);
  const running = instance !== null && runner?.instance.instance === instance.instance;
  const bundle: ScopedMessageAttachment | null = instance === null ? null : {
    originOperationId: instance.bundleOriginId,
    fileName: instance.bundleFileName,
    mediaType: pin.bundleMediaType ?? "application/zip",
    ciphertextBytes: pin.bundleCiphertextBytes ?? 0,
    plaintextBytes: pin.bundleBytes,
    // The host answers whether the file is here; a missing one is fetched, then opened.
    state: "available",
  };

  async function replace() {
    const result = await confirm({
      title: text.roomReplaceTitle,
      titleWrap: true,
      description: text.roomReplaceText,
      confirmLabel: text.roomReplaceConfirm,
      tone: "danger",
    });
    if (result.status === "confirmed") install(true);
  }

  // While the Yapp runs, the room's page is its chat: beside the pane, or as the strip of a
  // focused Yapp. With the chat off there is only the Yapp, and the page says so.
  if (running) {
    return (
      <section {...scope("root")} data-state="running">
        {chatView ?? (
          <HubEmptyState art={<WebxdcAppIcon />} size="panel" title={pin.name} description={text.roomChatOff}
            actions={<HubButton variant="secondary" onClick={() => void closeWebxdcRunner()}>{text.cardClose}</HubButton>}
          />
        )}
      </section>
    );
  }

  return (
    <section {...scope("root")} data-state={running ? "running" : "idle"}>
      <div {...scope("app")}>
        <WebxdcAppIcon />
        <div {...scope("titles")}>
          <h2 {...scope("name")} data-type="channel-title">{pin.name}</h2>
          <span {...scope("version")} data-type="caption" data-numeric="">{text.roomVersion(appRoomVersion(pin.bundleHash))}</span>
          <span {...scope("set-by")} data-type="caption">
            {text.roomSetBy(pinnedBy, formatDateTime(pin.pinnedAtMs, localeTag))}
          </span>
        </div>
      </div>
      {pin.needsNewer ? (
        // Forward behaviour: a mode this build does not run
        // never opens here; the room waits for the app update.
        <div {...scope("start")}>
          <p {...scope("unavailable")} data-type="body">{text.catalogNeedsNewer}</p>
          <UpdateYappersButton size="md" />
        </div>
      ) : instance === null || bundle === null ? (
        <HubEmptyState size="panel" title={text.roomWaitingTitle} description={text.roomWaitingLine} />
      ) : available === false ? (
        <p {...scope("unavailable")} data-type="body">
          {text.unavailableLine} <HubInfoTip label={text.unavailableTipLabel}>{text.unavailableTip}</HubInfoTip>
        </p>
      ) : (
        <div {...scope("start")}>
          {running ? (
            <HubButton variant="secondary" onClick={() => void closeWebxdcRunner()}>{text.cardClose}</HubButton>
          ) : (
            <>
              <HubButton variant="primary" disabled={available !== true}
                onClick={() => requestWebxdcOpen({ instance, chat, selfName, senderName: pinnedBy, bundle })}
              >
                {text.roomStart}
              </HubButton>
              <PendingReminderOpen instance={instance.instance} ready={available === true}
                open={() => requestWebxdcOpen({ instance, chat, selfName, senderName: pinnedBy, bundle })}
              />
            </>
          )}
          <p {...scope("warning")} data-type="caption">{text.paneWarning}</p>
        </div>
      )}
      {room.canInstall && !pin.needsNewer && (
        <div {...scope("manage")}>
          <HubButton variant="secondary" size="sm" disabled={available !== true} onClick={() => install(false)}>
            {text.roomUpdate}
          </HubButton>
          <HubButton variant="secondary" size="sm" disabled={available !== true} onClick={() => void replace()}>
            {text.roomReplace}
          </HubButton>
        </div>
      )}
    </section>
  );
}
