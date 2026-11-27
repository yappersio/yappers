import { describe, expect, it } from "vitest";

import type { LinkEdge, LinkNode } from "./decorSlots";
import {
  labelColumns,
  linkLabel,
  linkMapFacts,
  nodePath,
  summariseLinkMap,
  truncateLinkLabel,
  type LinkMapWords,
} from "./linkMapModel";

const me: LinkNode = { id: "me", kind: "self", label: "You" };
const peer = (id: string, extra: Partial<LinkNode> = {}): LinkNode => ({ id, kind: "peer", label: id, ...extra });
const device = (id: string, extra: Partial<LinkNode> = {}): LinkNode => ({ id, kind: "device", label: id, ...extra });
const server = (id: string, extra: Partial<LinkNode> = {}): LinkNode => ({ id, kind: "server", label: id, ...extra });
const edge = (to: string, path: LinkEdge["path"], live = false): LinkEdge => ({ from: "me", to, path, live });

const WORDS: LinkMapWords = {
  direct: "direct",
  relayed: "through a relay",
  connecting: "connecting",
  online: "online, no live link",
  device: "your device",
  state: (state) => state.toUpperCase(),
};

describe("summariseLinkMap", () => {
  it("keeps physical unknown/mixed connections live without claiming a direct path or voice pulse", () => {
    const nodes = [me, peer("unknown", { detail: "Connected · Path unknown" })];
    const edges: LinkEdge[] = [{ ...edge("unknown", null), connected: true }];
    expect(summariseLinkMap(nodes, edges)).toMatchObject({ direct: 0, relayed: 0, unlinked: 0,
      status: { kind: "live", links: 1 } });
    expect(linkMapFacts(nodes, edges, WORDS)[1].note).toBe("Connected · Path unknown");
    expect(edges[0].live).toBe(false);
  });
  it("counts a server as a live link, never as a person or one of your devices", () => {
    const summary = summariseLinkMap([me, server("mailbox"), peer("a")], [edge("mailbox", "direct"), edge("a", "relayed")]);
    expect(summary).toMatchObject({ peers: 1, devices: 0, servers: 1, direct: 1, relayed: 1 });
    expect(summary.status).toEqual({ kind: "live", links: 2 });
    expect(linkMapFacts([me, server("mailbox")], [edge("mailbox", "direct")], WORDS)[1].note).toBe("direct");
  });
  it("counts direct, relayed and opening links, and the people without one", () => {
    const summary = summariseLinkMap(
      [me, peer("a"), peer("b"), peer("c"), peer("d"), peer("e")],
      [edge("a", "direct"), edge("b", "direct"), edge("c", "relayed"), edge("d", "connecting")],
    );
    expect(summary).toMatchObject({ peers: 5, devices: 0, direct: 2, relayed: 1, connecting: 1, unlinked: 1 });
  });

  it("draws a person with several links by its best path: direct if any is", () => {
    const nodes = [me, peer("a"), peer("b"), peer("c")];
    const summary = summariseLinkMap(nodes, [
      edge("a", "relayed"),
      edge("a", "direct"),
      edge("b", "connecting"),
      edge("b", "relayed"),
      edge("c", "connecting"),
    ]);
    expect(summary).toMatchObject({ direct: 1, relayed: 1, connecting: 1, unlinked: 0 });
    expect(nodePath(nodes[1], [edge("a", "relayed"), edge("a", "direct")])).toBe("direct");
  });

  it("is live while any link is up, with the number of links", () => {
    expect(summariseLinkMap([me, peer("a"), peer("b")], [edge("a", "direct", true)]).status).toEqual({
      kind: "live",
      links: 1,
    });
    expect(
      summariseLinkMap([me, peer("a"), peer("b")], [edge("a", "relayed"), edge("b", "direct")]).status,
    ).toEqual({ kind: "live", links: 2 });
  });

  it("is connecting while links only open", () => {
    expect(summariseLinkMap([me, peer("a")], [edge("a", "connecting")]).status).toEqual({
      kind: "connecting",
      links: 1,
    });
  });

  it("is idle while people are here and no link is up", () => {
    expect(summariseLinkMap([me, peer("a"), peer("b")], []).status).toEqual({ kind: "idle" });
  });

  it("still counts a peer that just left, held in place: the map waits when the panel's note does", () => {
    const gone = peer("gone", { state: "inactive" });
    expect(summariseLinkMap([me, gone], []).status).toEqual({ kind: "idle" });
    const summary = summariseLinkMap([me, gone, peer("a"), peer("b")], [edge("a", "direct")]);
    expect(summary).toMatchObject({ peers: 3, direct: 1, unlinked: 2 });
    // Once the hold has run out the peer is gone from the nodes, and the map waits.
    expect(summariseLinkMap([me], []).status).toEqual({ kind: "waiting" });
  });

  it("waits while nobody but you is here", () => {
    expect(summariseLinkMap([me], []).status).toEqual({ kind: "waiting" });
    expect(summariseLinkMap([], []).status).toEqual({ kind: "waiting" });
  });

  it("counts a map of your own devices, this one included, and claims no link", () => {
    const summary = summariseLinkMap(
      [me, device("mac", { state: "active" }), device("phone", { state: "inactive" })],
      [edge("mac", null), edge("phone", null)],
    );
    expect(summary).toMatchObject({ peers: 0, devices: 2, direct: 0, relayed: 0, connecting: 0 });
    expect(summary.status).toEqual({ kind: "devices", count: 3 });
  });

  it("is live in a call that has one of your own devices linked, and counts it as a link", () => {
    const summary = summariseLinkMap([me, peer("a"), device("mac")], [edge("a", "direct"), edge("mac", "direct")]);
    expect(summary).toMatchObject({ peers: 1, devices: 1, direct: 2 });
    expect(summary.status).toEqual({ kind: "live", links: 2 });
  });
});

describe("linkMapFacts", () => {
  it("says how each node is reached, with the panel's own figure for the round trip", () => {
    const nodes = [
      me,
      peer("Aiko", { path: "direct", detail: "37 ms" }),
      peer("Sofia", { path: "relayed" }),
      peer("Mert"),
      peer("Lena", { path: "connecting" }),
      device("2B7E", { path: "direct" }),
      device("Laptop"),
    ];
    const edges = [edge("Aiko", "direct"), edge("Sofia", "relayed"), edge("Lena", "connecting"), edge("2B7E", "direct")];
    expect(linkMapFacts(nodes, edges, WORDS).map((fact) => [fact.label, fact.note])).toEqual([
      ["You", ""],
      ["Aiko", "direct, 37 ms"],
      ["Sofia", "through a relay"],
      ["Mert", "online, no live link"],
      ["Lena", "connecting"],
      ["2B7E", "your device, direct"],
      ["Laptop", "your device"],
    ]);
  });

  it("leaves out a peer that just left, and keeps a device in any state", () => {
    const facts = linkMapFacts(
      [me, peer("Gone", { state: "inactive" }), device("Old", { state: "inactive" })],
      [],
      WORDS,
    );
    expect(facts.map((fact) => fact.label)).toEqual(["You", "Old"]);
  });

  it("says a device's state only when it is not active", () => {
    const facts = linkMapFacts(
      [
        me,
        device("Mac", { state: "active" }),
        device("Old", { state: "inactive" }),
        device("Twin", { state: "conflict" }),
        device("Gone", { state: "revoked" }),
      ],
      [],
      WORDS,
    );
    expect(facts.map((fact) => fact.note)).toEqual([
      "",
      "your device",
      "your device, INACTIVE",
      "your device, CONFLICT",
      "your device, REVOKED",
    ]);
  });

  it("takes the path from the edges before the node's own", () => {
    const facts = linkMapFacts([me, peer("a", { path: "relayed" })], [edge("a", "direct")], WORDS);
    expect(facts[1].note).toBe("direct");
  });
});

describe("truncateLinkLabel", () => {
  it("returns a label that fits as it is", () => {
    expect(truncateLinkLabel("Aiko", 6)).toBe("Aiko");
    expect(truncateLinkLabel("Sam", 6)).toBe("Sam");
    expect(truncateLinkLabel("  Mert ", 6)).toBe("Mert");
  });

  it("cuts a long label to the width with an ellipsis", () => {
    expect(truncateLinkLabel("0e1eedbf0d1e", 8)).toBe("0e1eedb\u2026");
    expect(truncateLinkLabel("Bartholomew", 9)).toBe("Bartholo\u2026");
    for (const label of ["Zeynep", "Bartholomew", "0e1eedbf0d1e", "\u00c7ok Uzun \u0130simli Bir Ad"]) {
      expect(labelColumns(truncateLinkLabel(label, 7))).toBeLessThanOrEqual(7);
    }
  });

  it("counts wide characters as two columns and never splits one", () => {
    expect(labelColumns("\u6771\u4eac")).toBe(4);
    const cut = truncateLinkLabel("\u6771\u4eac\u30bf\u30ef\u30fc", 6);
    expect(cut).toBe("\u6771\u4eac\u2026");
    expect(labelColumns(cut)).toBeLessThanOrEqual(6);
  });

  it("keeps a whole emoji and a combined accent together", () => {
    const family = "\u{1F468}\u200d\u{1F469}\u200d\u{1F467}";
    expect(truncateLinkLabel(`${family}${family}${family}`, 5)).toBe(`${family}${family}\u2026`);
    const accented = "e\u0301".repeat(10);
    expect(truncateLinkLabel(accented, 4)).toBe(`${"e\u0301".repeat(3)}\u2026`);
  });

  it("can keep both ends, so two devices that differ at the tail stay apart", () => {
    const a = truncateLinkLabel("Device generation 2, ed5c016c0627", 12, "ends");
    const b = truncateLinkLabel("Device generation 1, afeef69f019d", 12, "ends");
    expect(a).not.toBe(b);
    expect(a.endsWith("0627")).toBe(true);
    expect(labelColumns(a)).toBeLessThanOrEqual(12);
    expect(linkLabel(device("Device generation 2, ed5c016c0627"), 12)).toBe(a);
    expect(linkLabel(peer("Device generation 2, ed5c016c0627"), 12)).toBe("Device gene\u2026");
  });

  it("copes with a width too small for anything", () => {
    expect(truncateLinkLabel("Aiko", 1)).toBe("\u2026");
    expect(truncateLinkLabel("Aiko", 0)).toBe("\u2026");
  });
});
