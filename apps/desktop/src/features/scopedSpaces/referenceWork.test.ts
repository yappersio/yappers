// G0 finding 6: the work on references grows with their number, not its square -- counted as the
// reviewer counted it, by the reads of the reference list.

import { describe, expect, it, vi } from "vitest";

import { adjustReferences } from "../composer/referenceModel";
import type { SpaceReference } from "../../state/sendIntents";

import { redactedFileText, withPrivateChannelSpans } from "./sendRedaction";

const STAFF = "2".repeat(64);

/** Counts the element reads of `references`, as the reviewer counted predicate calls. */
function counted(references: SpaceReference[]) {
  const visits = { count: 0 };
  const proxy = new Proxy(references, {
    get(target, property, receiver) {
      if (typeof property === "string" && /^\d+$/u.test(property)) visits.count += 1;
      return Reflect.get(target, property, receiver);
    },
  });
  return { proxy, visits };
}

describe("finding 6: reference work grows with the references, not their square", () => {
  it("normalizes only linear input even with overlapping runs of hashes", () => {
    const name = "#".repeat(99) + "x";
    const text = "#".repeat(400) + "X";
    const normalize = String.prototype.normalize;
    let units = 0;
    const spy = vi.spyOn(String.prototype, "normalize").mockImplementation(function (this: string, form) {
      units += this.length;
      return normalize.call(this, form);
    });
    try {
      const spans = withPrivateChannelSpans(text, [], [{ channelId: STAFF, name, channelType: "text", isPrivate: true }]);
      expect(spans).toEqual([{ start: 300, end: 401, kind: "channel", id: STAFF }]);
    } finally {
      spy.mockRestore();
    }
    expect(units).toBeLessThan(4 * (name.length + text.length));
  });

  it("masks typed names and renamed picks in generated plain-text attachments", async () => {
    const channels = [{ channelId: STAFF, name: ".staff", channelType: "text" as const, isPrivate: true }];
    const source = { known: () => channels, load: async () => {} };
    const picks = [{ start: 0, end: 6, kind: "channel" as const, id: STAFF }];
    expect(await redactedFileText("s", "#staff and #.staff", picks, source)).toBe("#… and #…");
  });

  it("matches whole names, preferring the longest private span at each hash", () => {
    const privateChannel = { channelId: STAFF, channelType: "text" as const, isPrivate: true };
    const text = "#straße room! #straße lobby";
    const channels = [
      { ...privateChannel, name: "STRASSE" },
      { ...privateChannel, name: "STRASSE ROOM" },
      { ...privateChannel, name: "STRASSE LOBBY", isPrivate: false, channelId: "1".repeat(64) },
    ];
    expect(withPrivateChannelSpans(text, [], channels, true)).toEqual([
      { start: 0, end: 12, kind: "channel", id: STAFF },
      { start: 14, end: 21, kind: "channel", id: STAFF },
    ]);
    expect(withPrivateChannelSpans("#straßen", [], channels)).toEqual([]);
  });

  const picks = (count: number) => {
    const text = "#c ".repeat(count);
    const references = Array.from({ length: count }, (_, index): SpaceReference => ({ start: index * 3, end: index * 3 + 2, kind: "channel", id: STAFF }));
    return { text, references };
  };

  it("deletes one of many repeated picks in O(n log n) reads", () => {
    const work = (count: number) => {
      const { text, references } = picks(count);
      const { proxy, visits } = counted(references);
      const next = text.slice(0, 3 * 250) + text.slice(3 * 250 + 3);
      expect(adjustReferences(text, next, proxy)).toHaveLength(count - 1);
      return visits.count;
    };
    const small = work(500);
    const large = work(1_000);
    expect(small).toBeLessThan(500 * 12);
    expect(large / small).toBeLessThan(2.5);
  });

  it("covers names at the send boundary in linear reads", () => {
    const work = (count: number) => {
      const { text, references } = picks(count);
      const { proxy, visits } = counted(references);
      withPrivateChannelSpans(text, proxy, [{ channelId: STAFF, name: "c", channelType: "text", isPrivate: true }]);
      return visits.count;
    };
    expect(work(1_000)).toBeLessThan(1_000 * 4);
    expect(work(1_000) / work(500)).toBeLessThan(2.5);
  });
});
