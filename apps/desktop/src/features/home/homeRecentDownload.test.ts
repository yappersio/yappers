import { describe, expect, it } from "vitest";

import type { InboxItem } from "../../app/notifications/inboxModel";
import type { DownloadEntry, DownloadFile } from "../downloads/downloadsStore";
import { downloadForInboxItem } from "./HomeRecent";

function item(key: string, kind: InboxItem["kind"] = "downloadComplete"): InboxItem {
  return {
    id: key,
    kind,
    at: 1,
    actor: "",
    context: "file.jpg",
    source: { type: "status", key, route: "/messages" },
    ext: {},
    acknowledgedAt: null,
    outcome: null,
    count: 1,
    receipts: [key],
  };
}

function entry(key: string, file: DownloadFile): DownloadEntry {
  return {
    key,
    accountId: "a".repeat(64),
    file,
    fileName: "file.jpg",
    mediaType: "image/jpeg",
    plaintextBytes: 2_048,
    senderName: "Elif",
    received: true,
    source: file.kind === "space"
      ? { kind: "space", spaceName: "Tokyo Crew", channelName: "general" }
      : { kind: "dm", peerName: "Elif" },
    listed: true,
    state: "done",
    receivedBytes: 2_048,
    bytesPerSecond: null,
    sample: null,
    movedAt: null,
    startedAt: 0,
    endedAt: 1,
    savedTo: null,
  };
}

const SPACE_FILE: DownloadFile = {
  kind: "space",
  spaceId: "b".repeat(64),
  channelId: "c".repeat(64),
  createOperationId: "d".repeat(32),
  originOperationId: "e".repeat(32),
};
const DM_FILE: DownloadFile = {
  kind: "dm",
  peerAccountId: "f".repeat(64),
  deliveryId: "1".repeat(32),
  contentId: "2".repeat(32),
};

// #222: a finished download on Home reads as its file, for a Space file and for a DM file alike.
describe("the Home download row's file", () => {
  it("finds a Space download by its origin operation", () => {
    const space = entry("a:space", SPACE_FILE);
    expect(downloadForInboxItem(item(`download:${SPACE_FILE.originOperationId}`), [space])).toBe(space);
  });

  it("finds a DM download by its content id", () => {
    const dm = entry("a:dm", DM_FILE);
    expect(downloadForInboxItem(item(`download:${DM_FILE.contentId}`), [dm])).toBe(dm);
  });

  it("reads the event kind a large transfer's key appends", () => {
    const space = entry("a:space", SPACE_FILE);
    const dm = entry("a:dm", DM_FILE);
    expect(downloadForInboxItem(
      item(`download:${SPACE_FILE.originOperationId}:downloadComplete`), [space])).toBe(space);
    expect(downloadForInboxItem(
      item(`download:${DM_FILE.contentId}:downloadComplete`), [dm])).toBe(dm);
  });

  it("leaves another event, or an unknown file, without a download", () => {
    const dm = entry("a:dm", DM_FILE);
    expect(downloadForInboxItem(item(`download:${DM_FILE.contentId}`, "mention"), [dm])).toBeUndefined();
    expect(downloadForInboxItem(item("download:" + "3".repeat(32)), [dm])).toBeUndefined();
    expect(downloadForInboxItem(item("news:other"), [dm])).toBeUndefined();
  });
});
