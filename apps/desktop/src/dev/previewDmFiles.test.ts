import { parseDmAttachment } from "../bridge/dmAttachmentDto";
import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildPreviewWorld,
  createDirectMessageBackend,
  createScopedBackend,
  previewIds,
  type PreviewHost,
  type PreviewScenarioName,
} from "../../e2e/preview/index.mjs";
import {
  commandErrorCode,
  getConversationPage,
  getConversationPageAround,
  type ConversationMessageSnapshot,
} from "../bridge/backend";
import {
  discardDmAttachmentSelection,
  dmExportAttachment,
  dmFetchAttachment,
  dmSendAttachments,
  dmSharedContent,
  pickDmAttachments,
  previewDmAttachment,
  removeDmAttachmentSelectionFile,
  scopedSharedContent,
  type DmSharedEntry,
  type DmSharedItem,
  type ScopedSharedItem,
} from "../bridge/dmAttachmentsBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const LOCAL = previewIds.localAccountId;
const KENJI = previewIds.account("kenji");
const LINA = previewIds.account("lina");
const TOKYO = previewIds.space("tokyo");
const TOKYO_GENERAL = previewIds.channel("tokyo", "general");

/** Puts the scenario's DM and Space backends behind the mocked `invoke`; `runScheduled` lands the waits. */
function install(scenario: PreviewScenarioName = "default") {
  const scheduled: (() => void)[] = [];
  const host: PreviewHost = {
    emit: () => undefined,
    revision: () => 12,
    accountId: () => LOCAL,
    deviceId: () => previewIds.localDeviceId,
    schedule: (callback) => {
      scheduled.push(callback);
    },
  };
  const world = buildPreviewWorld(scenario);
  const direct = createDirectMessageBackend(world, host);
  const scoped = createScopedBackend(world, host);
  vi.mocked(invoke).mockImplementation((command, args) =>
    direct.handles(command) ? direct.invoke(command, args) : scoped.invoke(command, args),
  );
  return {
    runScheduled() {
      for (const callback of scheduled.splice(0)) callback();
    },
  };
}

async function newest(peer: string): Promise<ConversationMessageSnapshot[]> {
  return (await getConversationPage(peer, null)).messages;
}

/** The name of each entry that is a file, in order. */
function fileNames(entries: readonly { item: DmSharedItem | ScopedSharedItem }[]): string[] {
  return entries.map((entry) =>
    entry.item.kind === "attachment" ? entry.item.attachment.fileName : "",
  );
}

/** The address of each entry that is a link, in order. */
function addresses(entries: readonly { item: DmSharedItem | ScopedSharedItem }[]): string[] {
  return entries.map((entry) => (entry.item.kind === "link" ? entry.item.url : ""));
}

async function everyEntry(peer: string, kind: "media" | "files" | "links"): Promise<DmSharedEntry[]> {
  const entries: DmSharedEntry[] = [];
  let cursor: string | null = null;
  let pages = 0;
  do {
    const page = await dmSharedContent(peer, kind, cursor, 30);
    entries.push(...page.entries);
    cursor = page.nextBeforeSeq;
    pages += 1;
  } while (cursor !== null && pages < 20);
  return entries;
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("the preview's files in direct messages (test round 1, T29h)", () => {
  it("gives every message a page the bridge reads, files in the four states", async () => {
    install();
    const messages = await newest(KENJI);
    const states = messages.flatMap((message) => message.attachments.map((file) => parseDmAttachment(file).state));
    expect(new Set(states)).toEqual(new Set(["available", "not_downloaded", "downloading", "failed"]));
    const failed = messages.flatMap((message) => message.attachments).find((file) => file.state === "failed");
    expect(failed?.failure).toBe("dm_attachment_sender_unreachable");
    // Delivery ids have the wire's shape: the DM file commands check it.
    expect(messages.every((message) => /^[0-9a-f]{32}$/u.test(message.deliveryId))).toBe(true);
  });

  it("picks, drops one file and sends the rest: the message lands with them, and the selection is spent", async () => {
    const { runScheduled } = install();
    const picked = await pickDmAttachments(KENJI);
    expect(picked?.files.map((file) => file.fileName)).toEqual(["kamakura-guide.pdf", "route-map.png"]);
    const remaining = await removeDmAttachmentSelectionFile(KENJI, picked!, 0);
    expect(remaining.selection?.files.map((file) => file.fileName)).toEqual(["route-map.png"]);
    const selection = remaining.selection!;
    const sending = dmSendAttachments(KENJI, "the map", {
      selectionToken: selection.selectionToken,
      generation: selection.generation,
    });
    runScheduled();
    const delivery = await sending;
    const [latest] = await newest(KENJI);
    expect(latest).toMatchObject({ direction: "outgoing", text: "the map", deliveryId: delivery.deliveryId });
    expect(latest?.attachments).toHaveLength(1);
    expect(latest?.attachments[0]).toMatchObject({
      fileName: "route-map.png",
      mediaType: "image/png",
      state: "available",
    });
    // The send consumed the selection: a second try with it is refused.
    const again = dmSendAttachments(KENJI, null, {
      selectionToken: selection.selectionToken,
      generation: selection.generation,
    });
    runScheduled();
    await expect(again).rejects.toMatchObject({ code: "space_attachment_selection_invalid" });
  });

  it("refuses a selection that was discarded, an old generation and a caption over its limit", async () => {
    const { runScheduled } = install();
    const picked = (await pickDmAttachments(KENJI))!;
    // The bridge refuses a caption over 8 KiB before it asks.
    await expect(
      dmSendAttachments(KENJI, "x".repeat(9_000), {
        selectionToken: picked.selectionToken,
        generation: picked.generation,
      }),
    ).rejects.toThrow("text is too long");
    const stale = dmSendAttachments(KENJI, null, {
      selectionToken: picked.selectionToken,
      generation: picked.generation + 1,
    });
    runScheduled();
    await expect(stale).rejects.toMatchObject({ code: "space_attachment_selection_invalid" });
    await discardDmAttachmentSelection(KENJI, picked.selectionToken);
    await expect(removeDmAttachmentSelectionFile(KENJI, picked, 0)).rejects.toMatchObject({
      code: "space_attachment_selection_invalid",
    });
  });

  it("fetches a file that is not on the device, then previews and saves it", async () => {
    const { runScheduled } = install();
    const held = (await newest(KENJI)).flatMap((message) =>
      message.attachments.map((file) => ({ message, file })),
    );
    const target = held.find(({ file }) => file.state === "not_downloaded")!;
    const args = [KENJI, target.message.deliveryId, target.file.contentId] as const;
    await expect(previewDmAttachment(...args)).rejects.toMatchObject({ code: "dm_attachment_not_downloaded" });
    const expectedMetadata = { fileName: target.file.fileName, mediaType: target.file.mediaType, plaintextBytes: target.file.plaintextBytes };
    await expect(dmExportAttachment(...args, expectedMetadata)).rejects.toMatchObject({ code: "dm_attachment_not_downloaded" });
    const fetching = dmFetchAttachment(...args, "manual", expectedMetadata);
    runScheduled();
    await expect(fetching).resolves.toEqual({ fetched: true, waiting: false });
    const after = (await newest(KENJI))
      .flatMap((message) => message.attachments)
      .find((file) => file.contentId === target.file.contentId);
    expect(after?.state).toBe("available");
    await expect(previewDmAttachment(...args)).resolves.toBeInstanceOf(ArrayBuffer);
    await expect(dmExportAttachment(...args, expectedMetadata)).resolves.toMatchObject({ fileBytes: target.file.plaintextBytes });
    // A second fetch of a file held is no work.
    await expect(dmFetchAttachment(...args, "manual", expectedMetadata)).resolves.toEqual({ fetched: true, waiting: false });
  });

  it("fails a fetch while the network is down, and remembers the failure with its code", async () => {
    install("offline");
    const held = (await newest(KENJI)).flatMap((message) => message.attachments.map((file) => ({ message, file })));
    const target = held.find(({ file }) => file.state === "not_downloaded")!;
    await expect(dmFetchAttachment(KENJI, target.message.deliveryId, target.file.contentId, "manual", {
      fileName: target.file.fileName, mediaType: target.file.mediaType, plaintextBytes: target.file.plaintextBytes,
    })).rejects.toMatchObject({
      code: "dm_attachment_network_unavailable",
    });
    const after = (await newest(KENJI))
      .flatMap((message) => message.attachments)
      .find((file) => file.contentId === target.file.contentId);
    expect(after).toMatchObject({ state: "failed", failure: "dm_attachment_network_unavailable" });
  });

  it("refuses a file of a DM it does not hold", async () => {
    install();
    await expect(dmFetchAttachment(KENJI, "0".repeat(32), "1".repeat(64), "manual", {
      fileName: "file.txt", mediaType: "text/plain", plaintextBytes: 12,
    })).rejects.toMatchObject({
      code: "dm_attachment_not_found",
    });
  });
});

describe("the preview's page around one DM (test round 1, T20 and T23)", () => {
  it("holds the DM, pages older ones on the cursor and says whether newer ones remain", async () => {
    install();
    const all = (await everyEntry(LINA, "files")).map((entry) => entry.deliveryId);
    const oldest = all.at(-1)!;
    const around = await getConversationPageAround(LINA, oldest);
    expect(around.messages.map((message) => message.deliveryId)).toContain(oldest);
    expect(around.hasNewer).toBe(true);
    // Newest first, and the cursor names the oldest message of the page.
    const seqs = around.messages.map((message) => Number(message.archiveSeq));
    expect(seqs).toEqual([...seqs].sort((a, b) => b - a));
    expect(around.nextBeforeSeq === null || around.nextBeforeSeq === String(seqs.at(-1))).toBe(true);
    const [newestOnPage] = await newest(LINA);
    const nearTheEnd = await getConversationPageAround(LINA, newestOnPage!.deliveryId);
    expect(nearTheEnd.hasNewer).toBe(false);
  });

  it("answers a DM this device does not archive with the history failure the panel reads as missing", async () => {
    install();
    await expect(getConversationPageAround(LINA, "0".repeat(32))).rejects.toMatchObject({
      code: "message_history_failed",
    });
  });
});

describe("the preview's shared content (test round 1, T23)", () => {
  it("lists a DM conversation's media, files and links in pages on the cursor, each thing once", async () => {
    install();
    const media = await everyEntry(LINA, "media");
    const files = await everyEntry(LINA, "files");
    expect(media.length + files.length).toBe(75);
    const keys = [...media, ...files].map((entry) => {
      if (entry.item.kind !== "attachment") throw new Error("expected a file");
      return `${entry.deliveryId}:${entry.item.attachment.contentId}`;
    });
    expect(new Set(keys).size).toBe(75);
    // Newest first.
    const times = media.map((entry) => entry.createdAtMs);
    expect(times).toEqual([...times].sort((a, b) => b - a));
    // A page holds about what was asked, and points on.
    const first = await dmSharedContent(LINA, "media", null, 10);
    expect(first.entries.length).toBeGreaterThanOrEqual(10);
    expect(first.nextBeforeSeq).not.toBeNull();
  });

  it("sorts media from files by the media type, and finds the links of the texts", async () => {
    install();
    const media = await everyEntry(KENJI, "media");
    expect(fileNames(media)).toEqual([
      "layout-24deb4.jfif",
      "develop-c41.mp4",
      "shibuya-roll-01.jpg",
      "shibuya-roll-02.jpg",
    ]);
    const files = await everyEntry(KENJI, "files");
    expect(fileNames(files)).toEqual([
      "lab-price-list.txt",
      "contact-sheet.pdf",
      "print-order.xlsx",
    ]);
    const links = await everyEntry(KENJI, "links");
    expect(addresses(links)).toEqual([
      "https://film.example.com/c41-guide",
      "https://preview.example.com/kenji/shibuya-roll",
      "https://video.example.com/watch/develop-c41",
      "https://prints.example.com/lab?ref=hub",
    ]);
  });

  it("shows a file the panel fetched as held on the next read, and a message sent as its newest entry", async () => {
    const { runScheduled } = install();
    const picked = (await pickDmAttachments(KENJI))!;
    const sending = dmSendAttachments(KENJI, "https://sent.example.com/x", {
      selectionToken: picked.selectionToken,
      generation: picked.generation,
    });
    runScheduled();
    await sending;
    const files = await everyEntry(KENJI, "files");
    expect(files[0]?.direction).toBe("outgoing");
    expect(fileNames(files.slice(0, 1))).toEqual(["kamakura-guide.pdf"]);
    const links = await everyEntry(KENJI, "links");
    expect(links[0]?.item).toEqual({ kind: "link", url: "https://sent.example.com/x" });
  });

  it("lists a Space channel's media, files and links the same way", async () => {
    install();
    const page = async (kind: "media" | "files" | "links") =>
      scopedSharedContent(TOKYO, TOKYO_GENERAL, kind, null, 30);
    const media = await page("media");
    expect(media.nextCursor).toBeNull();
    expect(fileNames(media.entries)).toEqual(["izakaya-menu.png", "shibuya-crossing.jpg"]);
    const files = await page("files");
    expect(fileNames(files.entries)).toEqual(["kamakura-itinerary.pdf"]);
    const links = await page("links");
    expect(addresses(links.entries)).toEqual([
      "https://izakaya.example.com/kamakura",
      "https://weather.example.com/kamakura",
      "https://timetable.example.com/shonan",
    ]);
  });

  it("refuses a channel the reader has no access to, and pages that walk past the end", async () => {
    install();
    const hubDevHidden = previewIds.channel("hub-dev", "hidden");
    await expect(
      scopedSharedContent(previewIds.space("hub-dev"), hubDevHidden, "media", null, 30),
    ).rejects.toSatisfy((error: unknown) => commandErrorCode(error).startsWith("scoped_"));
    const small = await scopedSharedContent(TOKYO, TOKYO_GENERAL, "links", null, 1);
    expect(small.entries).toHaveLength(1);
    expect(small.nextCursor).not.toBeNull();
    const next = await scopedSharedContent(TOKYO, TOKYO_GENERAL, "links", small.nextCursor, 1);
    expect(next.entries[0]?.item).not.toEqual(small.entries[0]?.item);
  });
});
