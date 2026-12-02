import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ConversationMessageSnapshot, DmAttachmentSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { WebxdcChannelInstance, WebxdcInstance } from "../../bridge/webxdcBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { PinnedYappsStripView, type PinnedYappChip } from "./PinnedYappsStrip";
import { channelPinnedYapps, dmPinnedYapps, MAX_PINNED_YAPPS } from "./pinnedYapps";

const PEER = "e".repeat(64);

function dmInstance(seq: number, overrides: Partial<WebxdcInstance> = {}): WebxdcInstance {
  return {
    instance: String(seq).padStart(32, "0"),
    peerAccountId: PEER,
    createdBy: PEER,
    context: "dm",
    manifestName: "Events",
    iconHash: null,
    bundleHash: "a".repeat(64),
    deliveryId: String(seq).padStart(32, "d"),
    bundleContentId: String(seq).padStart(64, "c"),
    bundleFileName: "events.xdc",
    bundleBytes: 12_000,
    lastSerial: 3,
    lastSeenSerial: 3,
    summary: "Sat 17:00 · Moda · 12 going",
    needsNewer: false,
    ...overrides,
  };
}

function bundleOf(instance: WebxdcInstance): DmAttachmentSnapshot {
  return {
    contentId: instance.bundleContentId,
    fileName: "events.xdc",
    mediaType: "application/zip",
    plaintextBytes: 12_000,
    state: "available",
    failure: null,
    fetchCancelId: null,
  };
}

function pinnedDm(instance: WebxdcInstance, direction: "incoming" | "outgoing" = "incoming"): ConversationMessageSnapshot {
  return {
    direction,
    peerAccountId: PEER,
    deliveryId: instance.deliveryId,
    packetId: "p".repeat(64),
    createdAtMs: 1,
    admittedAtMs: 1,
    archiveSeq: "1",
    text: "",
    replyTo: null,
    attachments: [bundleOf(instance)],
    pinned: true,
  };
}

describe("the pinned Yapps strip", () => {
  it("lists the pinned DM messages that are Yapps, newest pin first, and nothing else", () => {
    const events = dmInstance(1);
    const poll = dmInstance(2, { manifestName: "Poll", summary: "Pizza? 4 votes" });
    const newer = dmInstance(3, { needsNewer: true });
    const plain: ConversationMessageSnapshot = { ...pinnedDm(events), deliveryId: "f".repeat(32) };
    const strip = dmPinnedYapps(
      [pinnedDm(poll, "outgoing"), plain, pinnedDm(events), pinnedDm(newer)],
      [events, poll, newer],
    );
    expect(strip.map((entry) => entry.instance.manifestName)).toEqual(["Poll", "Events"]);
    expect(strip[0]!.outgoing).toBe(true);
    expect(strip[1]!.bundle.contentId).toBe(events.bundleContentId);
    // A chat with many pinned Yapps shows a bounded strip; the pinned list has the rest.
    const many = Array.from({ length: 20 }, (_, index) => dmInstance(index + 10));
    expect(dmPinnedYapps(many.map((instance) => pinnedDm(instance)), many)).toHaveLength(MAX_PINNED_YAPPS);
  });

  it("lists a channel's pinned Yapps once their instances are read", () => {
    const app: WebxdcChannelInstance = {
      instance: "9".repeat(32),
      roomId: "8".repeat(64),
      channelId: "7".repeat(64),
      operationId: "6".repeat(64),
      createdBy: "5".repeat(64),
      context: "group",
      manifestName: "Checklist",
      iconHash: null,
      bundleHash: "a".repeat(64),
      bundleOriginId: "4".repeat(64),
      bundleFileName: "checklist.xdc",
      bundleBytes: 3_412,
      lastSerial: 0,
      lastSeenSerial: 0,
      summary: "3 of 5 done",
      needsNewer: false,
    };
    const message = {
      messageId: "m".repeat(64),
      createOperationId: app.operationId,
      authorAccountId: app.createdBy,
      authorDeviceId: "",
      createdAtMs: 1,
      edited: false,
      content: {
        kind: "available",
        text: null,
        attachments: [{ originOperationId: app.bundleOriginId, fileName: "checklist.xdc", mediaType: "application/zip", ciphertextBytes: 3_500, plaintextBytes: 3_412, state: "available" }],
      },
      delivery: null,
      reactions: [],
      pinned: true,
      blockedAuthor: false,
      replyTo: null,
    } as unknown as ScopedMessage;
    expect(channelPinnedYapps([message], new Map())).toEqual([]);
    const strip = channelPinnedYapps([message], new Map([[app.operationId, app]]));
    expect(strip.map((entry) => entry.instance.summary)).toEqual(["3 of 5 done"]);
    expect(strip[0]!.authorAccountId).toBe(app.createdBy);
  });

  it("draws one labelled chip per Yapp with its name and newest summary, and nothing when empty", () => {
    const events = dmInstance(1);
    const chip: PinnedYappChip = {
      key: events.instance,
      name: "Events",
      summary: events.summary,
      running: false,
      request: {
        instance: events,
        chat: { kind: "dm", peerAccountId: PEER, name: "Kenji" },
        selfName: "Deniz",
        senderName: "Kenji",
        bundle: bundleOf(events),
      },
    };
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <PinnedYappsStripView chips={[chip, { ...chip, key: "2", name: "Poll", summary: null, running: true }]} ready />
      </I18nProvider>,
    );
    expect(html).toContain('aria-label="Pinned Yapps"');
    expect(html).toContain('aria-label="Open Events"');
    expect(html).toContain("Sat 17:00 · Moda · 12 going");
    expect(html.match(/data-part="chip"/gu)).toHaveLength(2);
    expect(html).toContain('data-state="running"');
    const empty = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <PinnedYappsStripView chips={[]} ready />
      </I18nProvider>,
    );
    expect(empty).toBe("");
  });
});
