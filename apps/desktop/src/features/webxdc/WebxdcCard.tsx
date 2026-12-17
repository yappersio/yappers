// A mini app message (note 33, S4): a card in place of the `.xdc` file, with the app's name, the
// newest update's summary as plain clipped text, who sent it and its size, and Open. On a platform
// that cannot run the sealed view the card stays calm and says where it opens, with a (?) tip; on a
// phone whose Android System WebView is too old it says so and opens its Google Play page (through
// the confirmed link opener).

import { UpdateYappersButton } from "../updates/UpdateYappersButton";
import { Blocks } from "lucide-react";
import { useEffect, useState } from "react";

import type { DmAttachmentSnapshot } from "../../bridge/backend";
import type { ScopedMessageAttachment } from "../../bridge/scopedMessageDto";
import type { WebxdcAnyInstance } from "../../bridge/webxdcBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { formatBytes } from "../../i18n/format";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubInfoTip } from "../../shared/ui/primitive/HubInfoTip";
import { useLinkOpener } from "../messageBody/linkOpen";
import { PendingReminderOpen } from "./PendingReminderOpen";
import { shownYappName } from "./yappName";
import { useYappIcon, type YappIconSource } from "./yappIcon";
import { closeWebxdcRunner } from "./webxdcRunner";
import { ANDROID_OUTDATED, ENGINE_CHECK_FAILED, requestWebxdcOpen, trackWebxdcCard, useWebxdcStore, WEBVIEW_OUTDATED, WEBVIEW_PLAY_URL, type WebxdcChat } from "./webxdcStore";

/** The update button for an Android System WebView too old to run mini apps. */
export function WebviewUpdateButton() {
  const { messages } = useI18n();
  const accountId = useWebxdcStore((state) => state.accountId);
  const openLink = useLinkOpener(accountId ?? "");
  return (
    <HubButton variant="secondary" size="sm" onClick={() => void openLink(WEBVIEW_PLAY_URL)}>
      {messages.webxdc.webviewUpdate}
    </HubButton>
  );
}

/**
 * The app's mark: the Yapp's own icon when `icon` names one the host can read, else a fixed glyph
 * on the look's accent tile (also while the icon loads, so the tile never changes size).
 */
export function WebxdcAppIcon({ size = "md", icon = null }: { size?: "sm" | "md"; icon?: YappIconSource | null }) {
  const url = useYappIcon(icon);
  const [broken, setBroken] = useState<string | null>(null);
  const own = url !== null && url !== broken;
  return (
    <span data-scope="webxdc-icon" data-part="root" data-size={size} data-icon={own ? "own" : undefined} aria-hidden="true"
      className="hub-has-scope hub-scope-webxdc-icon hub-has-part hub-part-root"
    >
      {own ? <img src={url} alt="" draggable={false} onError={() => setBroken(url)} /> : <Blocks focusable={false} />}
    </span>
  );
}

/** The name the chrome shows: the manifest's, else the file's; never one posing as the product. */
export function webxdcDisplayName(instance: Pick<WebxdcAnyInstance, "manifestName" | "bundleFileName">): string {
  return shownYappName(instance.manifestName.trim() || instance.bundleFileName);
}

export function WebxdcCard({
  instance,
  chat,
  selfName,
  senderName,
  bundle,
}: {
  instance: WebxdcAnyInstance;
  chat: WebxdcChat;
  selfName: string;
  senderName: string;
  /** The bundle's file in its DM or channel message. */
  bundle: DmAttachmentSnapshot | ScopedMessageAttachment;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.webxdc;
  const available = useWebxdcStore((state) => state.available);
  const running = useWebxdcStore((state) => state.runner?.instance.instance === instance.instance);
  const name = webxdcDisplayName(instance);
  const unavailable = available === false;
  const outdated = useWebxdcStore((state) => unavailable && state.unavailableCode === WEBVIEW_OUTDATED);
  const oldAndroid = useWebxdcStore((state) => unavailable && state.unavailableCode === ANDROID_OUTDATED);
  const engineCheck = useWebxdcStore((state) => unavailable && state.unavailableCode === ENGINE_CHECK_FAILED);
  const size = formatBytes(instance.bundleBytes, localeTag, messages.common.units);
  const operationId = "operationId" in instance ? instance.operationId : null;
  const cardChat = chat.kind === "dm" ? `dm:${chat.peerAccountId}` : `${chat.roomId}:${chat.channelId}`;
  // Yapp update refreshes read only the conversations with a card on screen.
  useEffect(() => trackWebxdcCard(chat, operationId), [cardChat, operationId]);
  // Forward behaviour: a Yapp a newer Yappers wrote never opens here, in any mode.
  const newer = instance.needsNewer;
  return (
    <div data-scope="webxdc-card" data-part="root"
      data-state={newer ? "newer" : unavailable ? "unavailable" : running ? "running" : "idle"}
      className="hub-has-scope hub-scope-webxdc-card hub-has-part hub-part-root"
    >
      <WebxdcAppIcon icon={{ kind: "instance", instance: instance.instance, iconHash: instance.iconHash }} />
      <div data-scope="webxdc-card" data-part="body" className="hub-has-scope hub-scope-webxdc-card hub-has-part hub-part-body">
        <span data-scope="webxdc-card" data-part="name" data-type="row-title"
          className="hub-has-scope hub-scope-webxdc-card hub-has-part hub-part-name"
        >
          {name}
        </span>
        <span data-scope="webxdc-card" data-part="summary" data-type="body"
          className="hub-has-scope hub-scope-webxdc-card hub-has-part hub-part-summary"
        >
          {instance.summary ?? text.term}
        </span>
        <span data-scope="webxdc-card" data-part="meta" data-type="caption" data-reason={outdated ? WEBVIEW_OUTDATED : undefined}
          className="hub-has-scope hub-scope-webxdc-card hub-has-part hub-part-meta"
        >
          {newer ? text.catalogNeedsNewer : outdated ? text.webviewOutdated : oldAndroid ? text.androidOutdated
            : engineCheck ? text.engineCheckFailedLine : unavailable ? text.unavailableLine : text.cardMeta(senderName, size)}
        </span>
      </div>
      <div data-scope="webxdc-card" data-part="action" className="hub-has-scope hub-scope-webxdc-card hub-has-part hub-part-action">
        {newer ? (
          <UpdateYappersButton />
        ) : outdated ? (
          <WebviewUpdateButton />
        ) : oldAndroid ? null : unavailable ? (
          <HubInfoTip label={text.unavailableTipLabel}>{text.unavailableTip}</HubInfoTip>
        ) : running ? (
          <HubButton variant="secondary" size="sm" onClick={() => void closeWebxdcRunner()}>
            {text.cardClose}
          </HubButton>
        ) : (
          <>
            <HubButton variant="primary" size="sm" disabled={available === null}
              onClick={() => requestWebxdcOpen({ instance, chat, selfName, senderName, bundle })}
            >
              {text.cardOpen}
            </HubButton>
            <PendingReminderOpen instance={instance.instance} ready={available === true}
              open={() => requestWebxdcOpen({ instance, chat, selfName, senderName, bundle })}
            />
          </>
        )}
      </div>
    </div>
  );
}
