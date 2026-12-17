// The pinned Yapps strip (2026-11-29): a chat's pinned Yapp messages as a row of chips above its
// history, each with the Yapp's mark, its name and its newest summary ("Sat 17:00 · Moda · 12
// going"); a tap opens it through the one gated open path. The row takes its own height, so it
// never covers a message; when it appears after the chat is already on screen it opens with a
// height morph instead of a jump. The last strip of each chat is kept in memory, so a chat opened
// again draws it at once, without the morph.

import { useEffect, useRef, useState } from "react";

import { pinnedDirectMessages, type ConversationMessageSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { scopedPinnedMessages } from "../../bridge/scopedMessagesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { PendingReminderOpen } from "./PendingReminderOpen";
import { WebxdcAppIcon, webxdcDisplayName } from "./WebxdcCard";
import { channelBundleMessages, channelPinnedYapps, dmPinnedYapps } from "./pinnedYapps";
import {
  refreshChannelApp,
  requestWebxdcOpen,
  trackWebxdcPinned,
  useWebxdcStore,
  type WebxdcChat,
  type WebxdcOpenRequest,
} from "./webxdcStore";

function scope(part: string) {
  return {
    "data-scope": "webxdc-pins",
    "data-part": part,
    className: `hub-has-scope hub-scope-webxdc-pins hub-has-part hub-part-${part}`,
  } as const;
}

/** One chip: what it shows and the open it makes. */
export interface PinnedYappChip {
  key: string;
  name: string;
  summary: string | null;
  running: boolean;
  request: WebxdcOpenRequest;
}

/** The strip itself; nothing at all when no Yapp is pinned. */
export function PinnedYappsStripView({ chips, ready }: { chips: readonly PinnedYappChip[]; ready: boolean }) {
  const { messages } = useI18n();
  const text = messages.webxdc;
  // Present from the first paint (a chat opened again): no morph. Arriving later: the morph.
  const presentAtMount = useRef(chips.length > 0);
  if (chips.length === 0) return null;
  return (
    <div {...scope("root")} data-enter={presentAtMount.current ? undefined : ""}>
    <nav {...scope("row")} aria-label={text.pinnedStrip}>
      {chips.map((chip) => (
        <button key={chip.key} type="button" {...scope("chip")} data-state={chip.running ? "running" : "idle"}
          aria-label={text.pinnedOpen(chip.name)} disabled={!ready}
          onClick={() => requestWebxdcOpen(chip.request)}
        >
          <WebxdcAppIcon size="sm"
            icon={{ kind: "instance", instance: chip.request.instance.instance, iconHash: chip.request.instance.iconHash }}
          />
          <span {...scope("name")} data-type="row-title" dir="auto">{chip.name}</span>
          {chip.summary !== null && chip.summary !== "" && (
            <span {...scope("summary")} data-type="caption" dir="auto">{chip.summary}</span>
          )}
          <PendingReminderOpen instance={chip.request.instance.instance} ready={ready}
            open={() => requestWebxdcOpen(chip.request)}
          />
        </button>
      ))}
    </nav>
    </div>
  );
}

/** The last pinned page each chat showed, so a chat opened again draws its strip at once. */
const lastDmPins = new Map<string, readonly ConversationMessageSnapshot[]>();
const lastChannelPins = new Map<string, readonly ScopedMessage[]>();

/**
 * A DM's strip. `pinsKey` moves whenever a pin of the loaded history changes; the pinned page is
 * read again then. The instances come from the conversation's own instance list.
 */
export function DmPinnedYappsStrip({
  peerAccountId,
  peerName,
  selfName,
  pinsKey,
}: {
  peerAccountId: string;
  peerName: string;
  selfName: string;
  pinsKey: string;
}) {
  const [pinned, setPinned] = useState(() => lastDmPins.get(peerAccountId) ?? []);
  const instances = useWebxdcStore((state) => state.instances.get(peerAccountId));
  const available = useWebxdcStore((state) => state.available);
  const running = useWebxdcStore((state) => state.runner?.instance.instance ?? null);
  useEffect(() => {
    let live = true;
    setPinned(lastDmPins.get(peerAccountId) ?? []);
    void pinnedDirectMessages(peerAccountId, null).then(
      (page) => {
        if (!live) return;
        lastDmPins.set(peerAccountId, page.messages);
        setPinned(page.messages);
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [peerAccountId, pinsKey]);
  const chat: WebxdcChat = { kind: "dm", peerAccountId, name: peerName };
  const chips = dmPinnedYapps(pinned, instances ?? []).map(({ instance, bundle, outgoing }): PinnedYappChip => ({
    key: instance.instance,
    name: webxdcDisplayName(instance),
    summary: instance.summary,
    running: running === instance.instance,
    request: { instance, chat, selfName, senderName: outgoing ? selfName : peerName, bundle },
  }));
  const showPins = chips.length > 0;
  useEffect(() => {
    if (!showPins) return;
    return trackWebxdcPinned({ kind: "dm", peerAccountId, name: peerName }, null);
  }, [peerAccountId, peerName, showPins]);
  return <PinnedYappsStripView key={peerAccountId} chips={chips} ready={available === true} />;
}

/** A group's or Space text channel's strip, read again whenever its pinned count moves. */
export function ChannelPinnedYappsStrip({
  spaceId,
  channelId,
  channelName,
  selfName,
  pinnedCount,
  nameOf,
}: {
  spaceId: string;
  channelId: string;
  channelName: string;
  selfName: string;
  pinnedCount: number;
  nameOf(accountId: string): string;
}) {
  const key = `${spaceId}:${channelId}`;
  const [pinned, setPinned] = useState(() => lastChannelPins.get(key) ?? []);
  const apps = useWebxdcStore((state) => state.channelApps);
  const available = useWebxdcStore((state) => state.available);
  const running = useWebxdcStore((state) => state.runner?.instance.instance ?? null);
  useEffect(() => {
    let live = true;
    setPinned(lastChannelPins.get(key) ?? []);
    if (pinnedCount === 0) {
      lastChannelPins.set(key, []);
      setPinned([]);
      return undefined;
    }
    void scopedPinnedMessages(spaceId, channelId, null).then(
      (page) => {
        if (!live) return;
        lastChannelPins.set(key, page.messages);
        setPinned(page.messages);
        for (const message of channelBundleMessages(page.messages)) {
          void refreshChannelApp(spaceId, channelId, message.createOperationId);
        }
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [key, spaceId, channelId, pinnedCount]);
  const chat: WebxdcChat = { kind: "channel", roomId: spaceId, channelId, name: channelName };
  const chips = channelPinnedYapps(pinned, apps).map(({ instance, bundle, authorAccountId }): PinnedYappChip => ({
    key: instance.instance,
    name: webxdcDisplayName(instance),
    summary: instance.summary,
    running: running === instance.instance,
    request: { instance, chat, selfName, senderName: nameOf(authorAccountId), bundle },
  }));
  const pinnedOperations = chips.flatMap((chip) => {
    const instance = chip.request.instance;
    return "operationId" in instance ? [instance.operationId] : [];
  }).join(",");
  useEffect(() => {
    const operations = pinnedOperations === "" ? [] : pinnedOperations.split(",");
    if (operations.length === 0) return;
    const pinnedChat: WebxdcChat = { kind: "channel", roomId: spaceId, channelId, name: channelName };
    const stops = operations.map((operationId) => trackWebxdcPinned(pinnedChat, operationId));
    return () => {
      for (const stop of stops) stop();
    };
  }, [spaceId, channelId, channelName, pinnedOperations]);
  return <PinnedYappsStripView key={key} chips={chips} ready={available === true} />;
}
