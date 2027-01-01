import { beforeEach, describe, expect, it } from "vitest";

import { parseDownloadProgress } from "../../bridge/downloadsBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import {
  applyDownloadProgress, anyDownloadRunning, clearEndedDownloads, downloadKey, downloadsStore,
  REMEMBERED_DOWNLOADS, settleDownload, startDownload, type DownloadFile,
} from "./downloadsStore";
import { downloadRunningLine, downloadSourceLine, downloadStatusLine } from "./downloadText";
import { downloadVisible } from "./downloadsWindowStore";
import { trackDownload } from "./trackDownload";

const ACCOUNT = "a".repeat(64);
const CONTENT = "c".repeat(64);
const dm = (contentId = CONTENT): DownloadFile => ({ kind: "dm", peerAccountId: "b".repeat(64), deliveryId: "d".repeat(32), contentId });
const space: DownloadFile = { kind: "space", spaceId: "1".repeat(64), channelId: "2".repeat(64),
  createOperationId: "3".repeat(64), originOperationId: "4".repeat(64) };

function start(file: DownloadFile, listed = true, at = 0) {
  return startDownload({ accountId: ACCOUNT, file, fileName: "5 Synth.wav", mediaType: "audio/wav",
    plaintextBytes: 1_000_000, senderName: "Kenji", received: true, source: { kind: "dm", peerName: "Kenji" }, listed }, at);
}
const entry = (file: DownloadFile) => downloadsStore.getState().entries.find((held) => held.key === downloadKey(ACCOUNT, file))!;
const units = enCatalog.common.units;
const text = enCatalog.downloads;

beforeEach(() => downloadsStore.setState({ entries: [] }));

it("hides locked downloads until the session opens without stopping them", () => {
  const direct = dm();
  start(direct);
  start(space);
  const status: import("../../bridge/chatLockBridge").ChatLockStatus = {
    canLock: true, deviceAuth: false, appPassword: true, entryVisible: true,
    entryUnread: 2, codeSet: false, locked: [`dm:${"b".repeat(64)}`, `group:${space.spaceId}`], sessionOpen: false, seq: 1,
  };
  for (const file of [direct, space]) {
    expect(downloadVisible(entry(file), { status })).toBe(false);
    expect(entry(file).state).toBe("running");
    expect(downloadVisible(entry(file), { status: { ...status, sessionOpen: true } })).toBe(true);
  }
});

describe("downloads store (test 0.0.1 #10-#12)", () => {
  it("starts a file once while it runs, and lists an automatic one a reader then asks for", () => {
    expect(start(dm(), false)).toBe(true);
    expect(start(dm(), true)).toBe(false);
    expect(downloadsStore.getState().entries).toHaveLength(1);
    expect(entry(dm()).listed).toBe(true);
    expect(anyDownloadRunning(downloadsStore.getState())).toBe(true);
  });

  it("turns ciphertext progress into the file's bytes and a smoothed speed", () => {
    start(dm(), true, 0);
    start(space, true, 0);
    applyDownloadProgress([{ kind: "dm", id: CONTENT, receivedBytes: 250, totalBytes: 1_000 }], 1_000);
    expect(entry(dm()).receivedBytes).toBe(250_000);
    expect(entry(dm()).bytesPerSecond).toBeNull();
    expect(entry(space).receivedBytes).toBeNull();
    applyDownloadProgress([{ kind: "dm", id: CONTENT, receivedBytes: 500, totalBytes: 1_000 }], 2_000);
    expect(entry(dm()).bytesPerSecond).toBe(250_000);
    applyDownloadProgress([{ kind: "dm", id: CONTENT, receivedBytes: 1_000, totalBytes: 1_000 }], 3_000);
    // 250 KB/s, then 500 KB/s measured: the average moves 40% of the way.
    expect(entry(dm()).bytesPerSecond).toBe(350_000);
    expect(downloadRunningLine(entry(dm()), "en", units, text)).toBe("100% \u{b7} 341.8 KB/s");
  });

  it("says whom a direct message's file waits for while no bytes come, not a speed of nothing", () => {
    start(dm(), true, 0);
    const line = () => downloadRunningLine(entry(dm()), "en", units, text);
    const report = (receivedBytes: number, at: number) =>
      applyDownloadProgress([{ kind: "dm", id: CONTENT, receivedBytes, totalBytes: 1_000 }], at);
    report(0, 500);
    report(0, 1_500);
    expect(line()).not.toContain("Kenji");
    report(0, 2_500);
    expect(line()).toBe("Waiting for Kenji");
    report(400, 3_500);
    expect(line()).toMatch(/^40% \u{b7} .+\/s$/u);
    // A short gap is no wait; a longer one is, with the share that came.
    report(400, 4_500);
    expect(line()).toContain("/s");
    report(400, 5_500);
    expect(line()).toBe("40% \u{b7} Waiting for Kenji");
    expect(downloadRunningLine({ ...entry(dm()), received: false }, "en", units, text)).toBe("40% \u{b7} Waiting for your other device");
  });

  it("keeps a listed download once it ends and drops an automatic one that did not finish", () => {
    start(dm(), true);
    start(dm("e".repeat(64)), false);
    settleDownload(downloadKey(ACCOUNT, dm()), "done", 5);
    settleDownload(downloadKey(ACCOUNT, dm("e".repeat(64))), "failed", 5);
    const [done] = downloadsStore.getState().entries;
    expect(downloadsStore.getState().entries).toHaveLength(1);
    expect(done).toMatchObject({ state: "done", receivedBytes: 1_000_000, endedAt: 5 });
    expect(downloadStatusLine(done!, "en", units, text)).toBe("976.6 KB");
    clearEndedDownloads(ACCOUNT);
    expect(downloadsStore.getState().entries).toHaveLength(0);
  });

  it("remembers a bounded number of ended downloads, never dropping a running one", () => {
    start(dm("f".repeat(64)), true);
    for (let index = 0; index < REMEMBERED_DOWNLOADS + 5; index += 1) {
      const file = dm(index.toString(16).padStart(64, "0"));
      start(file);
      settleDownload(downloadKey(ACCOUNT, file), "cancelled");
    }
    const entries = downloadsStore.getState().entries;
    expect(entries.filter((held) => held.state !== "running")).toHaveLength(REMEMBERED_DOWNLOADS);
    expect(entries.some((held) => held.state === "running")).toBe(true);
  });

  it("settles a tracked download by its outcome and starts nothing for a file already running", async () => {
    const begin = { accountId: ACCOUNT, file: space, fileName: "a.pdf", mediaType: "application/pdf", plaintextBytes: 10,
      senderName: "Aiko", received: true, source: { kind: "space" as const, spaceName: "Tokyo Crew", channelName: "general" }, listed: true };
    let finish: (outcome: "done") => void = () => undefined;
    const running = trackDownload(begin, () => new Promise((resolve) => { finish = resolve; }));
    let second = false;
    expect(await trackDownload(begin, async () => { second = true; return "done"; })).toBe("running");
    expect(second).toBe(false);
    finish("done");
    expect(await running).toBe("done");
    expect(entry(space).state).toBe("done");
    expect(downloadSourceLine(entry(space).source, text)).toBe("Tokyo Crew \u{b7} #general");
    expect(await trackDownload(begin, async () => "dropped")).toBe("dropped");
    expect(downloadsStore.getState().entries).toHaveLength(0);
  });

  it("reads the backend's progress report strictly", () => {
    expect(parseDownloadProgress([{ kind: "space", id: "4".repeat(64), receivedBytes: 3, totalBytes: 9 }]))
      .toEqual([{ kind: "space", id: "4".repeat(64), receivedBytes: 3, totalBytes: 9 }]);
    expect(() => parseDownloadProgress([{ kind: "mirror", id: "4".repeat(64), receivedBytes: 3, totalBytes: 9 }])).toThrow();
    expect(() => parseDownloadProgress([{ kind: "dm", id: "4".repeat(64), receivedBytes: -1, totalBytes: 9 }])).toThrow();
    expect(() => parseDownloadProgress([{ kind: "dm", id: "4".repeat(64), receivedBytes: 1, totalBytes: 9, extra: 1 }])).toThrow();
  });
});
