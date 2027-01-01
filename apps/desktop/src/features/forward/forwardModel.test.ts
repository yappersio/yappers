import { describe, expect, it } from "vitest";

import {
  FORWARD_TARGET_LIMIT,
  forwardNeedsAttach,
  forwardPayload,
  forwardSections,
  failedForwards,
  forwardSummary,
  isSourceChat,
  missingFiles,
  searchTargets,
  targetKey,
  toggleTarget,
  type ForwardFile,
  type ForwardTarget,
} from "./forwardModel";

const file = (available: boolean): ForwardFile => ({
  kind: "dm", peerAccountId: "p", deliveryId: "d", contentId: available ? "c1" : "c2",
  fileName: "photo.png", mediaType: "image/png", plaintextBytes: 10, available,
});
const ana: ForwardTarget = { kind: "dm", peerAccountId: "ana", name: "Ana" };
const bo: ForwardTarget = { kind: "dm", peerAccountId: "bo", name: "Bo" };
const family: ForwardTarget = { kind: "channel", spaceId: "g1", channelId: "c", name: "Family", spaceName: "", group: true };
const general: ForwardTarget = { kind: "channel", spaceId: "s1", channelId: "general", name: "general", spaceName: "Makers", group: false };
const random: ForwardTarget = { kind: "channel", spaceId: "s1", channelId: "random", name: "random", spaceName: "Makers", group: false };

describe("retry selection", () => {
  it("keeps only failed destinations and their reasons", () => {
    const failed = { target: bo, ok: false as const, errorCode: "slow_mode" };
    expect(failedForwards([{ target: ana, ok: true }, failed])).toEqual([failed]);
  });
});

describe("what a message forwards", () => {
  it("forwards text, files with their caption, and a sticker alone", () => {
    expect(forwardPayload({ readable: true, special: false, text: "hi", files: [], sticker: null }))
      .toEqual({ text: "hi", files: [], sticker: null });
    expect(forwardPayload({ readable: true, special: false, text: "look", files: [file(true)], sticker: null }))
      .toEqual({ text: "look", files: [file(true)], sticker: null });
    const sticker = { kind: "dm" as const, peerAccountId: "p", deliveryId: "d", title: "wave" };
    expect(forwardPayload({ readable: true, special: false, text: "", files: [file(true)], sticker }))
      .toEqual({ text: "", files: [], sticker });
  });

  it("offers no Forward on polls, mini apps, GIFs, unreadable or empty messages", () => {
    expect(forwardPayload({ readable: true, special: true, text: "Poll: lunch?", files: [], sticker: null })).toBeNull();
    expect(forwardPayload({ readable: false, special: false, text: "hi", files: [], sticker: null })).toBeNull();
    expect(forwardPayload({ readable: true, special: false, text: "   ", files: [], sticker: null })).toBeNull();
    expect(forwardPayload({ readable: true, special: false, text: null, files: [], sticker: null })).toBeNull();
  });

  it("needs the attach permission for files and stickers, not for text", () => {
    expect(forwardNeedsAttach({ text: "hi", files: [], sticker: null })).toBe(false);
    expect(forwardNeedsAttach({ text: "", files: [file(true)], sticker: null })).toBe(true);
    expect(forwardNeedsAttach({ text: "", files: [],
      sticker: { kind: "dm", peerAccountId: "p", deliveryId: "d", title: "wave" } })).toBe(true);
  });

  it("names the files this device must download first", () => {
    const payload = { text: "", files: [file(true), file(false)], sticker: null };
    expect(missingFiles(payload)).toEqual([file(false)]);
  });
});

describe("the forward picker", () => {
  it("searches people by name and channels by channel or Space name", () => {
    const targets = [ana, bo, family, general, random];
    expect(searchTargets(targets, "")).toEqual(targets);
    expect(searchTargets(targets, "bo")).toEqual([bo]);
    expect(searchTargets(targets, "makers")).toEqual([general, random]);
    expect(searchTargets(targets, "FAM")).toEqual([family]);
  });

  it("sections people, groups, then each Space in order", () => {
    const sections = forwardSections([general, ana, family, random, bo]);
    expect(sections.map((section) => [section.kind, section.targets.map(targetKey)])).toEqual([
      ["people", ["dm:ana", "dm:bo"]],
      ["groups", ["channel:g1:c"]],
      ["space", ["channel:s1:general", "channel:s1:random"]],
    ]);
    expect(sections[2].title).toBe("Makers");
  });

  it("ticks up to the limit and says when a tick did not take", () => {
    let chosen: ForwardTarget[] = [];
    for (let index = 0; index < FORWARD_TARGET_LIMIT; index += 1) {
      chosen = toggleTarget(chosen, { kind: "dm", peerAccountId: `p${index}`, name: `P${index}` }, true).chosen;
    }
    expect(chosen).toHaveLength(FORWARD_TARGET_LIMIT);
    const over = toggleTarget(chosen, ana, true);
    expect(over.limited).toBe(true);
    expect(over.chosen).toHaveLength(FORWARD_TARGET_LIMIT);
    const untick = toggleTarget(chosen, chosen[0], false);
    expect(untick).toEqual({ chosen: chosen.slice(1), limited: false });
    // Ticking a chat already chosen changes nothing.
    expect(toggleTarget([ana], ana, true)).toEqual({ chosen: [ana], limited: false });
  });

  it("does not offer the chat the message comes from", () => {
    expect(isSourceChat(ana, { kind: "dm", peerAccountId: "ana" })).toBe(true);
    expect(isSourceChat(general, { kind: "channel", spaceId: "s1", channelId: "general" })).toBe(true);
    expect(isSourceChat(random, { kind: "channel", spaceId: "s1", channelId: "general" })).toBe(false);
    expect(isSourceChat(ana, { kind: "channel", spaceId: "s1", channelId: "general" })).toBe(false);
  });

  it("sums a run up as sent, partly failed or failed", () => {
    expect(forwardSummary([{ target: ana, ok: true }, { target: bo, ok: true }]))
      .toEqual({ tone: "positive", kind: "sent", sent: 2, failed: 0 });
    expect(forwardSummary([{ target: ana, ok: true }, { target: bo, ok: false, errorCode: "x" }]))
      .toEqual({ tone: "danger", kind: "partly", sent: 1, failed: 1 });
    expect(forwardSummary([{ target: ana, ok: false, errorCode: "x" }]))
      .toEqual({ tone: "danger", kind: "failed", sent: 0, failed: 1 });
  });
});
