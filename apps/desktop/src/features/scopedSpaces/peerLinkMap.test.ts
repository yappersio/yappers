import { describe, expect, it } from "vitest";

import { spaceHeaderFacts, withLocalPresence } from "../../app/shell/spacePresence";
import type { ScopedMemberPresence, ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { summariseLinkMap } from "../../shared/theme/linkMapModel";

import { memberTally, memberViews, peersPending } from "./memberSections";
import { PEER_MAP_SELF_NODE, peerLinkMap } from "./peerLinkMap";

const LOCAL = "0".repeat(64);
const id = (digit: string) => digit.repeat(64);
const NAMES = { A: "Aiko Tanaka", B: "Sofia Rossi", C: "Mert Kaya", D: "Elif Yildiz", E: "Kenji Sato", F: "Lina" } as const;

function member(accountId: string, extra: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember {
  return {
    accountId,
    isOwner: false,
    isLocal: false,
    displayName: null,
    membershipOperationId: accountId,
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    photoHash: null,
    profileRevision: null,
    automated: false,
    ...extra,
  };
}

const MEMBERS: ScopedSpaceMember[] = [
  member(LOCAL, { isLocal: true }),
  member(id("a"), { isOwner: true }),
  member(id("b")),
  member(id("c")),
  member(id("d")),
  member(id("e")),
  member(id("f")),
];

const naming = {
  localAccountId: LOCAL,
  localName: null,
  youLabel: "You",
  // Friends' names, as the panel names a member (`scopedAuthor`).
  contacts: Object.entries(NAMES).map(([key, displayName]) => ({
    accountId: id(key.toLowerCase()),
    state: "accepted" as const,
    requestId: null,
    canAccept: false,
    canIgnore: false,
    canBlock: true,
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, automated: false, revision: 1 },
  })),
  memberNames: new Map<string, string>(),
};

const LABELS = { you: "You", rtt: enCatalog.spaceAdmin.rtt };

function row(accountId: string, online: boolean, link: ScopedMemberPresence["link"] = null): ScopedMemberPresence {
  return { accountId, online, lastSeenMs: online ? null : 5, link };
}

/** Aiko direct 37 ms, Sofia relayed, Mert online without a session, Elif offline, Kenji a session of unknown path. */
const MIXED: ScopedSpacePresence = {
  sharing: true,
  members: [
    row(LOCAL, true),
    row(id("a"), true, { path: "direct", rttMs: 37 }),
    row(id("b"), true, { path: "relayed", rttMs: 140 }),
    row(id("c"), true),
    row(id("d"), false),
    row(id("e"), true, { path: "unknown", rttMs: null }),
    row(id("f"), false),
  ],
};

const NOBODY: ScopedSpacePresence = {
  sharing: true,
  members: MEMBERS.map((entry) => row(entry.accountId, entry.isLocal)),
};

function mapOf(presence: ScopedSpacePresence | null) {
  const views = memberViews(MEMBERS, presence, naming, []);
  return { views, map: peerLinkMap(views, LABELS) };
}

describe("peerLinkMap", () => {
  it("draws you and each member online, by the path of this device's session with it", () => {
    const { map } = mapOf(MIXED);
    expect(map.nodes).toEqual([
      { id: PEER_MAP_SELF_NODE, kind: "self", label: "You" },
      { id: id("a"), kind: "peer", label: "Aiko", path: "direct", detail: "37 ms" },
      { id: id("b"), kind: "peer", label: "Sofia", path: "relayed", detail: "140 ms" },
      { id: id("c"), kind: "peer", label: "Mert" },
      { id: id("e"), kind: "peer", label: "Kenji" },
    ]);
    expect(map.edges).toEqual([
      { from: PEER_MAP_SELF_NODE, to: id("a"), path: "direct", live: false },
      { from: PEER_MAP_SELF_NODE, to: id("b"), path: "relayed", live: false },
    ]);
  });

  it("leaves the reader, and every member that is not online, off the map", () => {
    const { map } = mapOf(MIXED);
    const drawn = map.nodes.map((node) => node.id);
    expect(drawn).not.toContain(LOCAL);
    expect(drawn).not.toContain(id("d"));
    expect(drawn).not.toContain(id("f"));
  });

  it("draws a member online without a session as a node with no line, never leaves it out", () => {
    const { map } = mapOf(MIXED);
    const mert = map.nodes.find((node) => node.id === id("c"));
    expect(mert).toEqual({ id: id("c"), kind: "peer", label: "Mert" });
    expect(map.edges.some((edge) => edge.to === id("c"))).toBe(false);
  });

  it("never draws the reader's own account as a peer, whatever its other devices report", () => {
    // Even a presence row that names a session with the reader's own account (its other device).
    const { map } = mapOf({
      ...MIXED,
      members: MIXED.members.map((entry) =>
        entry.accountId === LOCAL ? { ...entry, link: { path: "direct" as const, rttMs: 3 } } : entry,
      ),
    });
    expect(map.nodes.map((node) => node.id)).not.toContain(LOCAL);
    expect(map.edges.map((edge) => edge.to)).not.toContain(LOCAL);
    expect(map.nodes.filter((node) => node.kind === "self")).toHaveLength(1);
  });

  it("draws one node for a member, whatever its devices: the link presence reports for the account", () => {
    // Presence reports one link per account (the newest live session), so one node and one edge.
    const { map } = mapOf(MIXED);
    const ids = map.nodes.map((node) => node.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(map.edges.filter((edge) => edge.to === id("a"))).toHaveLength(1);
  });

  it("claims nobody before presence answers", () => {
    expect(mapOf(null).map.nodes).toEqual([{ id: PEER_MAP_SELF_NODE, kind: "self", label: "You" }]);
  });

  it("draws the reader dimmed while it hides its status, and as itself while it shares", () => {
    const shared = mapOf(MIXED).map;
    expect(shared.nodes[0]).toEqual({ id: PEER_MAP_SELF_NODE, kind: "self", label: "You" });
    const hidden = mapOf({ ...MIXED, sharing: false }).map;
    expect(hidden.nodes[0]).toEqual({
      id: PEER_MAP_SELF_NODE,
      kind: "self",
      label: "You",
      state: "inactive",
    });
    // Only the reader's own row follows the choice: the members and their lines stay.
    expect(hidden.nodes.slice(1)).toEqual(shared.nodes.slice(1));
    expect(hidden.edges).toEqual(shared.edges);
  });

  it("keeps every member in the member list's place whatever the state of its link", () => {
    const withLinks = mapOf(MIXED).map.nodes.map((node) => node.id);
    const noLinks = mapOf({
      ...MIXED,
      members: MIXED.members.map((entry) => ({ ...entry, link: null })),
    }).map.nodes.map((node) => node.id);
    const swapped = mapOf({
      ...MIXED,
      members: MIXED.members.map((entry) =>
        entry.accountId === id("c") ? { ...entry, link: { path: "direct" as const, rttMs: 9 } } : entry,
      ),
    }).map.nodes.map((node) => node.id);
    expect(noLinks).toEqual(withLinks);
    expect(swapped).toEqual(withLinks);
  });

  it("words the round trip as the panel's row does", () => {
    const { map, views } = mapOf(MIXED);
    for (const view of views) {
      const node = map.nodes.find((candidate) => candidate.id === view.accountId);
      if (node === undefined || view.rttMs === null || view.path === null) continue;
      expect(node.detail).toBe(enCatalog.spaceAdmin.rtt(view.rttMs));
    }
    expect(map.nodes.find((node) => node.id === id("a"))?.detail).toBe("37 ms");
  });

  it("gives a member with no measured round trip no figure", () => {
    const { map } = mapOf({
      ...MIXED,
      members: MIXED.members.map((entry) =>
        entry.accountId === id("a") ? { ...entry, link: { path: "direct" as const, rttMs: null } } : entry,
      ),
    });
    expect(map.nodes.find((node) => node.id === id("a"))).toEqual({
      id: id("a"),
      kind: "peer",
      label: "Aiko",
      path: "direct",
    });
  });
});

// The map, the panel's rows and tally, its "Waiting for peers" rule and the header's count are made
// from one presence answer: whatever the answer, they name the same people over the same paths.
describe("peerLinkMap agrees with the panel and the header", () => {
  const answers: Record<string, ScopedSpacePresence> = {
    mixed: MIXED,
    nobody: NOBODY,
    "only sessions": {
      sharing: true,
      members: MEMBERS.map((entry) => row(entry.accountId, true, entry.isLocal ? null : { path: "direct", rttMs: 20 })),
    },
    "reader hides its status": { ...MIXED, sharing: false },
    "the reader's own row reads offline": {
      ...MIXED,
      members: MIXED.members.map((entry) => (entry.accountId === LOCAL ? row(LOCAL, false) : entry)),
    },
    "everyone online, all relayed": {
      sharing: true,
      members: MEMBERS.map((entry) => row(entry.accountId, true, entry.isLocal ? null : { path: "relayed", rttMs: null })),
    },
  };

  for (const [name, presence] of Object.entries(answers)) {
    it(`names the same people over the same paths: ${name}`, () => {
      const views = memberViews(MEMBERS, presence, naming, []);
      const map = peerLinkMap(views, LABELS);
      const summary = summariseLinkMap(map.nodes, map.edges);
      const tally = memberTally(views);
      const header = spaceHeaderFacts(null, MEMBERS.length, withLocalPresence(presence, LOCAL));
      const readerOnline = presence.sharing ? 1 : 0;

      // The panel's tally and the header's session counts.
      expect(summary.direct).toBe(tally.direct);
      expect(summary.relayed).toBe(tally.relayed);
      expect(summary.direct).toBe(header.peers?.direct);
      expect(summary.relayed).toBe(header.peers?.relayed);
      // Who is online: everyone the panel counts and the header counts, but the reader.
      expect(summary.peers).toBe((tally.online ?? 0) - readerOnline);
      expect(summary.peers).toBe((header.online ?? 0) - readerOnline);
      // Each row's path is its node's path; a member the rows show online is a node.
      for (const view of views) {
        const node = map.nodes.find((candidate) => candidate.id === view.accountId);
        if (view.isLocal || view.presence !== "online") {
          expect(node).toBeUndefined();
          continue;
        }
        expect(node?.path).toBe(view.path === "direct" || view.path === "relayed" ? view.path : undefined);
      }
      // The "Waiting for peers" note and the map's Waiting agree.
      expect(summary.status.kind === "waiting").toBe(peersPending(views));
    });
  }

  it("is idle, not live, while people are online and this device holds no session", () => {
    const { map } = mapOf({
      sharing: true,
      members: MEMBERS.map((entry) => row(entry.accountId, true)),
    });
    expect(summariseLinkMap(map.nodes, map.edges).status).toEqual({ kind: "idle" });
  });

  it("is live once a session is up, with its number of links", () => {
    const { map } = mapOf(MIXED);
    expect(summariseLinkMap(map.nodes, map.edges).status).toEqual({ kind: "live", links: 2 });
  });

  it("waits while nobody but the reader is online", () => {
    const { map } = mapOf(NOBODY);
    expect(summariseLinkMap(map.nodes, map.edges).status).toEqual({ kind: "waiting" });
  });
});
