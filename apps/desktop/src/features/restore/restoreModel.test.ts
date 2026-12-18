import { describe, expect, it } from "vitest";

import type { BackupMergeReview, DeviceSnapshot, OwnDeviceReview, RestoreBackupSearch, RestoreCopyKey } from "../../bridge/backend";

import {
  askCode, askOffersItself, askPhase, coalescedReads, mergeNames, mergeSummary, recheckedRemovalTargets, RESTORE_ASK_POLL_MS,
  RESTORE_STEP_POLL_MS, liveReviewRows, restorePollMs, restoreRemovalTargets, restoreStepHolds, reviewDeviceSelected, searchOpen,
  searchSummary, unusedDevices, unusedReviewRows, withReviewChoice,
} from "./restoreModel";

const key: RestoreCopyKey = {
  owner: "a".repeat(64), version: "3", authorDeviceId: "b".repeat(64), authorGeneration: 1, ciphertextHash: "c".repeat(64),
};
const unlock = { kind: "needs_unlock", action: { kind: "fetch", target: "d".repeat(64) } } as const;
const review = {
  kind: "confirm_install", action: { kind: "install", key, token: "e".repeat(64) },
  version: "3", holderAccount: null, holderName: null, foundAtMs: 1, preview: null, newerKnown: null,
} as const;

it("does not offer a friend while the restored account is connecting to its own computer", () => {
  const searching = { kind: "searching", foreground: true, untilMs: 100, deviceName: "My MacBook" } as const;
  expect(restoreStepHolds(searching)).toBe(true);
  expect(askOffersItself(true, false, searching)).toBe(false);
  const synced = { ...searching, deviceSynced: true };
  expect(restoreStepHolds(synced)).toBe(false);
  expect(askOffersItself(true, false, synced)).toBe(false);
  expect(searchSummary(synced)).toBeNull();
  expect(askOffersItself(true, false, { ...searching, deviceName: null })).toBe(true);
});

function device(id: string, extra: Partial<DeviceSnapshot> = {}): DeviceSnapshot {
  return { deviceId: id, deviceGeneration: 1, status: "active", isLocal: false, irohEndpointId: null, name: null, platform: null,
    addedAtMs: null, lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false, ...extra };
}

describe("the restore step (#32/#34)", () => {
  it("holds the person while the search is in its foreground window, found, waiting for an unlock or installed", () => {
    expect(restoreStepHolds(null)).toBe(false);
    expect(restoreStepHolds({ kind: "none" })).toBe(false);
    expect(restoreStepHolds({ kind: "searching", untilMs: 1, foreground: true })).toBe(true);
    expect(restoreStepHolds({ kind: "searching", untilMs: 1, foreground: false })).toBe(false);
    expect(restoreStepHolds({ kind: "found", version: "3" })).toBe(true);
    expect(restoreStepHolds(unlock)).toBe(false);
    expect(restoreStepHolds({ kind: "ended", installed: false })).toBe(false);
    expect(restoreStepHolds(review)).toBe(true);
    expect(restoreStepHolds(review, true)).toBe(false);
    expect(restoreStepHolds({ kind: "changed" })).toBe(false);
    expect(restoreStepHolds({ kind: "failed" })).toBe(false);
    expect(restoreStepHolds({ kind: "asking", holderName: null, phase: "connecting" })).toBe(false);
  });

  it("holds for an installed copy only while that exact delivery is outstanding (#65)", () => {
    const installed: RestoreBackupSearch = { kind: "installed", version: "3", contacts: 1, contactsWaiting: 0, contactsFailed: 0,
      spaces: 0, recordsLeft: 0, key, ciphertextHash: null, preferences: null, settingsSkipped: [], history: null };
    expect(restoreStepHolds(installed)).toBe(true);
    expect(restoreStepHolds(installed, true)).toBe(false);
    expect(restoreStepHolds({ ...installed, key: null })).toBe(false);
    expect(searchSummary(installed)).toBe("waiting");
    expect(searchSummary({ ...installed, key: null })).toBe("restored");
  });

  it("pre-selects the unused devices, and the strip names the unused ones still on the account", () => {
    expect(restoreRemovalTargets([
      { deviceId: "a", deviceGeneration: 1, name: null, platform: null, lastSeenMs: null, unused: true, unseenSinceRestore: false, inactive: false },
      { deviceId: "b", deviceGeneration: 1, name: null, platform: null, lastSeenMs: 5, unused: false, unseenSinceRestore: false, inactive: false },
    ], null, new Map()).map((entry) => entry.deviceId)).toEqual(["a"]);
    const devices = [device("local", { isLocal: true, unused: true }), device("old", { unused: true }),
      device("gone", { unused: true, status: "revoked" }), device("removing", { unused: true, removal: "removing" }),
      device("used")];
    expect(unusedDevices(devices).map((entry) => entry.deviceId)).toEqual(["old"]);
  });

  it("shows no strip for a restored sibling merely unseen since the restore, but the restore step still reviews it (#84)", () => {
    const recent = device("recent", { unused: false, unseenSinceRestore: true });
    const unknown = device("unknown", { unused: false, unseenSinceRestore: true });
    const old = device("old", { unused: true, unseenSinceRestore: false });
    expect(unusedDevices([recent, unknown, old]).map((entry) => entry.deviceId)).toEqual(["old"]);
    const restoreRow = { deviceId: "recent", deviceGeneration: 1, name: null, platform: null, lastSeenMs: null,
      unused: false, unseenSinceRestore: true, inactive: false };
    expect(restoreRemovalTargets([restoreRow], null, new Map()).map((entry) => entry.deviceId)).toEqual(["recent"]);
    expect(unusedReviewRows([restoreRow], [recent]).map((entry) => entry.deviceId)).toEqual(["recent"]);
    expect(unusedReviewRows([restoreRow], [device("recent")])).toEqual([]);
  });

  it("warns of a review row only while the live list names it unused or unseen since the restore, by account device and generation (#66/#84)", () => {
    const review = (id: string, generation = 1) => ({ deviceId: id, deviceGeneration: generation, name: null, platform: null,
      lastSeenMs: null, unused: true, unseenSinceRestore: false, inactive: false });
    const rows = [review("old"), review("used"), review("again", 1)];
    const live = [device("old", { unused: true }), device("used"), device("again", { unused: true, deviceGeneration: 2 })];
    expect(unusedReviewRows(rows, live).map((entry) => entry.deviceId)).toEqual(["old"]);
    expect(unusedReviewRows(rows, [device("old", { unused: true, status: "revoked" })])).toEqual([]);
    expect(unusedReviewRows(rows, [device("old", { unused: true, removal: "publishing" })])).toEqual([]);
    expect(unusedReviewRows(rows, [])).toEqual([]);
  });

  it("keeps the review rows still on the account and a failed removal for retry (#66)", () => {
    const review = (id: string) => ({ deviceId: id, deviceGeneration: 1, name: null, platform: null, lastSeenMs: null,
      unused: true, unseenSinceRestore: false, inactive: false });
    const rows = [review("gone"), review("revoked"), review("failed"), review("kept")];
    const live = [device("revoked", { status: "revoked" }), device("failed", { removal: "failed" }), device("kept")];
    expect(liveReviewRows(rows, live).map((entry) => entry.deviceId)).toEqual(["failed", "kept"]);
    expect(liveReviewRows(rows, null)).toEqual(rows);
  });

  it("updates review facts and automatic selections from the latest matching live device, keeping explicit choices (#84)", () => {
    const reviewed = (extra: Partial<OwnDeviceReview> = {}): OwnDeviceReview => ({
      deviceId: "laptop", deviceGeneration: 1, name: "Laptop", platform: "linux", lastSeenMs: 100,
      unused: false, unseenSinceRestore: true, inactive: false, ...extra,
    });
    const laptop = reviewed();
    const rows = liveReviewRows([laptop], [device("laptop", {
      name: "Work laptop", platform: "windows", lastActiveAtMs: 200, unused: false, unseenSinceRestore: false,
    })]);
    expect(rows).toEqual([{ ...laptop, name: "Work laptop", platform: "windows", lastSeenMs: 200,
      unused: false, unseenSinceRestore: false }]);
    expect(restoreRemovalTargets([laptop], [device("laptop", { lastActiveAtMs: 200, unused: false, unseenSinceRestore: false })], new Map())).toEqual([]);
    // A kept device's suppressed flags in the live projection also clear its automatic selection.
    expect(restoreRemovalTargets([laptop], [device("laptop", { lastActiveAtMs: 200, unused: false, unseenSinceRestore: false })], new Map())).toEqual([]);
    // A different generation is not the reviewed device.
    expect(liveReviewRows([laptop], [device("laptop", { deviceGeneration: 2, unused: true, unseenSinceRestore: true })])).toEqual([]);
    // Already removing or publishing rows are not targeted.
    expect(restoreRemovalTargets([laptop], [device("laptop", { unseenSinceRestore: true, removal: "removing" })], new Map())).toEqual([]);

    // An explicit check on an unflagged device survives live flags staying clear.
    const desk = reviewed({ deviceId: "desk", unused: false, unseenSinceRestore: false });
    const checked = withReviewChoice(new Map(), desk, true);
    expect(restoreRemovalTargets([desk], [device("desk")], checked).map((row) => row.deviceId)).toEqual(["desk"]);
    // An explicit uncheck of a flagged device survives the live flags still being set.
    const unchecked = withReviewChoice(new Map(), laptop, false);
    expect(restoreRemovalTargets([laptop], [device("laptop", { unseenSinceRestore: true })], unchecked)).toEqual([]);
    // Rechecking before removal uses the latest flags: a device that synced after review drops out.
    expect(restoreRemovalTargets([laptop], [device("laptop", { lastActiveAtMs: 200, unseenSinceRestore: true })], new Map())).toHaveLength(1);
    expect(restoreRemovalTargets([laptop], [device("laptop", { lastActiveAtMs: 200, unseenSinceRestore: false })], new Map())).toEqual([]);
  });

  it("keeps a cleared keep flag on tied or missing contact times and after a fresh post-password review (#84)", () => {
    const reviewed = (extra: Partial<OwnDeviceReview> = {}): OwnDeviceReview => ({
      deviceId: "laptop", deviceGeneration: 1, name: "Laptop", platform: "linux", lastSeenMs: 100,
      unused: true, unseenSinceRestore: false, inactive: false, ...extra,
    });
    const cleared = reviewed({ lastSeenMs: 100, unused: false, unseenSinceRestore: false });
    const cachedWarning = device("laptop", { lastActiveAtMs: 100, unused: true, unseenSinceRestore: false });
    expect(liveReviewRows([cleared], [cachedWarning])[0]).toMatchObject({
      lastSeenMs: 100, unused: false, unseenSinceRestore: false,
    });
    expect(restoreRemovalTargets([cleared], [cachedWarning], new Map())).toEqual([]);
    expect(unusedReviewRows([cleared], [cachedWarning])).toEqual([]);

    const flagged = reviewed({ lastSeenMs: 100, unused: true, unseenSinceRestore: false });
    const cachedCleared = device("laptop", { lastActiveAtMs: 100, unused: false, unseenSinceRestore: false });
    expect(liveReviewRows([flagged], [cachedCleared])[0]).toMatchObject({
      lastSeenMs: 100, unused: false, unseenSinceRestore: false,
    });
    expect(restoreRemovalTargets([flagged], [cachedCleared], new Map())).toEqual([]);

    const clearedNativeNull = reviewed({ lastSeenMs: null, unused: false, unseenSinceRestore: false });
    const warningSnapshotNull = device("laptop", { lastActiveAtMs: null, unused: false, unseenSinceRestore: true });
    expect(liveReviewRows([clearedNativeNull], [warningSnapshotNull])[0]).toMatchObject({
      lastSeenMs: null, unused: false, unseenSinceRestore: false,
    });
    expect(restoreRemovalTargets([clearedNativeNull], [warningSnapshotNull], new Map())).toEqual([]);
    const flaggedNativeNull = reviewed({ lastSeenMs: null, unused: false, unseenSinceRestore: true });
    const clearedSnapshotNull = device("laptop", { lastActiveAtMs: null, unused: false, unseenSinceRestore: false });
    expect(restoreRemovalTargets([flaggedNativeNull], [clearedSnapshotNull], new Map())).toEqual([]);

    // A fresh post-password review that cleared the flags never restores an automatic target,
    // even with a stale cached warning or a later cached warning timestamp.
    expect(recheckedRemovalTargets([flagged], [cleared], [cachedWarning], new Map())).toEqual([]);
    const newerCachedWarning = device("laptop", { lastActiveAtMs: 200, unused: true, unseenSinceRestore: true });
    expect(recheckedRemovalTargets([flagged], [cleared], [newerCachedWarning], new Map())).toEqual([]);
    // A deliberate choice stays separate and is still kept.
    const deliberate = withReviewChoice(new Map(), reviewed({ unused: false }), true);
    expect(recheckedRemovalTargets([reviewed({ unused: false })], [cleared], [cachedWarning], deliberate)
      .map((row) => row.deviceId)).toEqual(["laptop"]);
  });

  it("keeps fresher native review evidence over a stale snapshot in both arrival orders (#84)", () => {
    const native = (extra: Partial<OwnDeviceReview> = {}): OwnDeviceReview => ({
      deviceId: "laptop", deviceGeneration: 1, name: "Laptop", platform: "linux", lastSeenMs: 200,
      unused: false, unseenSinceRestore: false, inactive: false, ...extra,
    });
    // The native review saw the reconnection (200, cleared) before the cached snapshot (100, flagged).
    const staleSnapshot = device("laptop", {
      lastActiveAtMs: 100, unused: true, unseenSinceRestore: true, inactive: true,
    });
    const freshRows = liveReviewRows([native()], [staleSnapshot]);
    expect(freshRows[0]).toMatchObject({
      lastSeenMs: 200, unused: false, unseenSinceRestore: false, inactive: false,
    });
    expect(reviewDeviceSelected(freshRows[0]!, new Map())).toBe(false);
    expect(restoreRemovalTargets([native()], [staleSnapshot], new Map())).toEqual([]);
    expect(unusedReviewRows([native()], [staleSnapshot])).toEqual([]);

    // The reverse order: an older flagged native review response arrives after a newer projection.
    const olderNative = native({ lastSeenMs: 100, unused: true, unseenSinceRestore: true, inactive: true });
    const newerSnapshot = device("laptop", {
      lastActiveAtMs: 200, unused: false, unseenSinceRestore: false, inactive: false,
    });
    const superseded = liveReviewRows([olderNative], [newerSnapshot]);
    expect(superseded[0]).toMatchObject({
      lastSeenMs: 200, unused: false, unseenSinceRestore: false, inactive: false,
    });
    expect(reviewDeviceSelected(superseded[0]!, new Map())).toBe(false);
    expect(restoreRemovalTargets([olderNative], [newerSnapshot], new Map())).toEqual([]);
    expect(unusedReviewRows([olderNative], [newerSnapshot])).toEqual([]);

    // Until a newer projection arrives, the fresh native observation remains the one shown.
    const newerStillSeen = device("laptop", {
      lastActiveAtMs: 300, unused: false, unseenSinceRestore: false, inactive: false,
    });
    expect(liveReviewRows(freshRows, [newerStillSeen])[0]?.lastSeenMs).toBe(300);
  });

  it("rechecks confirmed removal targets after the password step against fresh facts (#84)", () => {
    const reviewed = (extra: Partial<OwnDeviceReview> = {}): OwnDeviceReview => ({
      deviceId: "laptop", deviceGeneration: 1, name: "Laptop", platform: "linux", lastSeenMs: 100,
      unused: true, unseenSinceRestore: false, inactive: false, ...extra,
    });
    const laptop = reviewed();
    const freshCleared = reviewed({ lastSeenMs: 200, unused: false, unseenSinceRestore: false });
    const snapshot = device("laptop", { lastActiveAtMs: 200, unused: false, unseenSinceRestore: false });
    // Automatic selection drops when the fresh native facts cleared its flag.
    expect(recheckedRemovalTargets([laptop], [freshCleared], [snapshot], new Map())).toEqual([]);
    // A deliberate choice stays even when the flags cleared meanwhile.
    const deliberate = withReviewChoice(new Map(), reviewed({ unused: false }), true);
    expect(recheckedRemovalTargets([reviewed({ unused: false })], [freshCleared], [snapshot], deliberate)
      .map((row) => row.deviceId)).toEqual(["laptop"]);
    // A fresh automatic selection the user never confirmed is never added to the removal.
    const phone = reviewed({ deviceId: "phone", deviceGeneration: 1, lastSeenMs: null, unused: true });
    expect(recheckedRemovalTargets([laptop], [freshCleared, phone], [snapshot], new Map())).toEqual([]);
    // A changed generation under the confirmed device id is not the confirmed target.
    const replaced = reviewed({ deviceGeneration: 2, lastSeenMs: null, unused: true });
    expect(recheckedRemovalTargets([laptop], [replaced], [device("laptop", { deviceGeneration: 2, unused: true })], new Map()))
      .toEqual([]);
  });

  it("reads on its own only while the step shows a running search (G7-03)", () => {
    const searching = { kind: "searching", untilMs: 1, foreground: true } as const;
    expect(restorePollMs("backup", searching)).toBe(RESTORE_STEP_POLL_MS);
    expect(restorePollMs("backup", { kind: "found", version: "3" })).toBe(RESTORE_STEP_POLL_MS);
    expect(restorePollMs("backup", unlock)).toBe(RESTORE_STEP_POLL_MS);
    expect(restorePollMs("backup", { kind: "asking", holderName: null, phase: "found" })).toBe(RESTORE_STEP_POLL_MS);
    expect(restorePollMs("idle", searching)).toBeNull();
    expect(restorePollMs("done", searching)).toBeNull();
    expect(restorePollMs("backup", null)).toBeNull();
    expect(restorePollMs("idle", { kind: "none" })).toBeNull();
    expect(restorePollMs("backup", { kind: "ended", installed: true })).toBeNull();
    expect(restorePollMs("backup", { kind: "installed", version: "3", contacts: 1, contactsWaiting: 0, contactsFailed: 0, spaces: 0, recordsLeft: 0, ciphertextHash: null,
      key, preferences: null, settingsSkipped: [], history: null })).toBeNull();
  });

  it("reads faster while a direct ask of a friend runs, on any step (#59)", () => {
    expect(restorePollMs("done", { kind: "none" }, true)).toBe(RESTORE_ASK_POLL_MS);
    expect(restorePollMs("idle", null, true)).toBe(RESTORE_ASK_POLL_MS);
    expect(restorePollMs("done", { kind: "none" }, false)).toBeNull();
  });

  it("offers the ask by itself only on a restored device, until dismissed, while no copy is found (#59)", () => {
    const searching = { kind: "searching", untilMs: 1, foreground: true } as const;
    expect(askOffersItself(true, false, searching)).toBe(true);
    // #65: only an unresolved restore still in its foreground window offers the ask by itself.
    expect(askOffersItself(true, false, { kind: "none" })).toBe(false);
    expect(askOffersItself(true, false, { kind: "ended", installed: false })).toBe(false);
    expect(askOffersItself(true, false, { ...searching, foreground: false })).toBe(false);
    expect(askOffersItself(false, false, searching)).toBe(false);
    expect(askOffersItself(true, true, searching)).toBe(false);
    expect(askOffersItself(true, false, null)).toBe(false);
    expect(askOffersItself(true, false, { kind: "ended", installed: true })).toBe(false);
    expect(askOffersItself(true, false, { kind: "found", version: "3" })).toBe(false);
    expect(askOffersItself(true, false, { kind: "asking", holderName: null, phase: "connecting" })).toBe(false);
  });

  it("offers the ask by itself only when the restore's source permits it, chosen now or kept with the restore (#65)", () => {
    const searching = { kind: "searching", untilMs: 1, foreground: true } as const;
    expect(askOffersItself(true, false, searching, "friend")).toBe(true);
    expect(askOffersItself(true, false, { ...searching, source: "friend" })).toBe(true);
    for (const source of ["device", "file", "empty"] as const) {
      expect(askOffersItself(true, false, searching, source)).toBe(false);
      expect(askOffersItself(true, false, { ...searching, source })).toBe(false);
    }
  });

  it("shows the ask's phase from the search, else connecting (#59)", () => {
    expect(askPhase(null)).toBe("connecting");
    expect(askPhase({ kind: "searching", untilMs: 1, foreground: false })).toBe("connecting");
    expect(askPhase({ kind: "asking", holderName: "Kenji", phase: "restoring" })).toBe("restoring");
  });

  it("asks with a short code in its displayed form or a permanent code, and nothing else (#59)", () => {
    expect(askCode(" 4xh2k9mq7r ")).toBe("4XH2K-9MQ7R");
    expect(askCode("4XH2K-9MQ")).toBeNull();
    expect(askCode("")).toBeNull();
    expect(askCode("https://example.com/invite")).toBeNull();
    expect(askCode("yappers:aaaqeayeaudaocajbifqydiob4")).toBe("YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4");
    expect(askCode("https://yapp.contact/#AAAQEAYEAUDAOCAJBIFQYDIOB4")).toBe("YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4");
    expect(askCode("YAPPERS:abc")).toBeNull();
  });

  it("sums the search up in one word for Settings (#59)", () => {
    expect(searchSummary(null)).toBeNull();
    expect(searchSummary({ kind: "searching", untilMs: 1, foreground: false })).toBe("searching");
    expect(searchSummary({ kind: "asking", holderName: null, phase: "found" })).toBe("restoring");
    expect(searchSummary(unlock)).toBe("searching");
    expect(searchSummary({ kind: "needs_unlock", action: review.action })).toBe("waiting");
    expect(searchSummary({ kind: "ended", installed: true })).toBe("restored");
    expect(searchSummary({ kind: "ended", installed: false })).toBe("not_found");
    expect(searchSummary({ kind: "none" })).toBe("not_found");
  });

  it("never overlaps reads: calls during one run get exactly one more run after it (G1-01)", async () => {
    const releases: (() => void)[] = [];
    let running = 0, maxRunning = 0, runs = 0;
    const read = coalescedReads(() => {
      runs += 1; running += 1; maxRunning = Math.max(maxRunning, running);
      return new Promise<void>((resolve) => releases.push(() => { running -= 1; resolve(); }));
    });
    const first = read();
    const second = read();
    const third = read();
    expect(runs).toBe(1);
    releases.shift()!();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(runs).toBe(2);
    releases.shift()!();
    await Promise.all([first, second, third]);
    expect(runs).toBe(2);
    expect(maxRunning).toBe(1);
    const fourth = read();
    expect(runs).toBe(3);
    releases.shift()!();
    await fourth;
  });

  it("keeps reading after a failed run", async () => {
    let runs = 0;
    const read = coalescedReads(async () => { runs += 1; if (runs === 1) throw new Error("locked"); });
    await read();
    await read();
    expect(runs).toBe(2);
  });
});

describe("a friend's copy on a working device (owner request 2026-11-06)", () => {
  const review = (extra: Partial<BackupMergeReview> = {}): BackupMergeReview => ({
    offerId: "a".repeat(64), holderName: "Ada", createdAtMs: 1, friends: [], spaces: [], settings: 0, documents: [], ...extra,
  });

  it("adds nothing when no friend, Space or setting is missing here", () => {
    expect(mergeSummary(review(), 0)).toBeNull();
    expect(mergeSummary(review(), 2)).toEqual({ friends: [], spaces: [], settings: 2 });
    expect(mergeSummary(review({ settings: 1, spaces: ["Book club"] }), 1)).toEqual({ friends: [], spaces: ["Book club"], settings: 2 });
  });

  it("asks without installing whenever no restore search is open", () => {
    expect(searchOpen({ kind: "none" })).toBe(false);
    expect(searchOpen({ kind: "ended", installed: true })).toBe(false);
    expect(searchOpen({ kind: "searching", untilMs: 1, foreground: false })).toBe(true);
    expect(searchOpen({ kind: "asking", holderName: null, phase: "found" })).toBe(true);
  });

  it("lists the count and the first names, then how many more", () => {
    expect(mergeNames([])).toBe("0");
    expect(mergeNames([null, null])).toBe("2");
    expect(mergeNames(["Ada", " Can "])).toBe("2 \u00b7 Ada, Can");
    expect(mergeNames(["Ada", null, "Can", "Deniz", "Ece"])).toBe("5 \u00b7 Ada, Can, Deniz +2");
  });
});
