import { describe, expect, it } from "vitest";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";

import { scopedMemberNames } from "./scopedTimelineAdapter";
import { scopedVoiceDeviceKey } from "./scopedVoiceModel";
import {
  NO_VOICE_PRESENCE,
  VOICE_SELF_NODE,
  formatVoiceClock,
  formatVoiceDuration,
  parseVoicePresence,
  voiceChannelLiveSince,
  voiceChannelNumber,
  voiceDeviceCode,
  voiceFirstName,
  voiceJoinOrder,
  voiceLinkMap,
  voiceOthersOnline,
  voiceParticipantName,
  voiceSlowestRoundTrip,
  voiceStageCounts,
  voiceStageCrowd,
  voiceTileBaseState,
  voiceTilePath,
  voiceTileState,
  voiceTiles,
  type VoicePeerLink,
} from "./voiceStageModel";

const LOCAL = "a".repeat(64);
const MERT = "b".repeat(64);
const LENA = "c".repeat(64);
const AIKO = "d".repeat(64);

function participant(
  accountId: string,
  sinceMs: number,
  overrides: Partial<ScopedVoiceParticipant> = {},
): ScopedVoiceParticipant {
  return { video: false,
    accountId,
    displayName: null,
    deviceId: `${accountId.slice(0, 1)}-device`,
    muted: false,
    deafened: false,
    sinceMs,
    isLocal: false,
    blocked: false,
    link: { state: "connected", path: "direct", initiator: true },
    ...overrides,
  };
}

const NO_LINKS: ReadonlyMap<string, VoicePeerLink> = new Map();
const nameOf = (item: ScopedVoiceParticipant) => `${item.accountId.slice(0, 4)} Surname`;
const relayedLink = { state: "connected", path: "relayed", initiator: false } as const;

describe("tile state", () => {
  it("puts deafened before muted, and says listening only while this device hears the channel", () => {
    const base = participant(MERT, 1);
    expect(voiceTileBaseState({ ...base, muted: true, deafened: true }, true)).toBe("deafened");
    expect(voiceTileBaseState({ ...base, muted: true }, true)).toBe("muted");
    expect(voiceTileBaseState(base, true)).toBe("listening");
    // Not joined, or joined without media: nobody can be called listening or speaking.
    expect(voiceTileBaseState(base, false)).toBe("present");
    expect(voiceTileBaseState({ ...base, muted: true }, false)).toBe("muted");
  });

  it("applies the speaking set only to a listening participant", () => {
    expect(voiceTileState("listening", true)).toBe("speaking");
    expect(voiceTileState("listening", false)).toBe("listening");
    expect(voiceTileState("muted", true)).toBe("muted");
    expect(voiceTileState("present", true)).toBe("present");
  });
});

describe("voiceTilePath", () => {
  it("maps this device's link to each participant onto the path line", () => {
    expect(voiceTilePath(participant(LOCAL, 1, { isLocal: true, link: null }))).toBe("self");
    expect(voiceTilePath(participant(MERT, 1, { link: null }))).toBe("none");
    expect(voiceTilePath(participant(MERT, 1, { link: { state: "dialing" } }))).toBe("connecting");
    expect(voiceTilePath(participant(MERT, 1, { link: { state: "awaiting_peer" } }))).toBe(
      "connecting",
    );
    expect(
      voiceTilePath(participant(MERT, 1, { link: { state: "retrying", reason: "busy" } })),
    ).toBe("reconnecting");
    expect(voiceTilePath(participant(MERT, 1))).toBe("direct");
    expect(voiceTilePath(participant(MERT, 1, { link: relayedLink }))).toBe("relayed");
    expect(
      voiceTilePath(
        participant(MERT, 1, { link: { state: "connected", path: "unknown", initiator: false } }),
      ),
    ).toBe("none");
  });
});

describe("voiceTiles", () => {
  const participants = [
    participant(MERT, 30),
    participant(LOCAL, 50, { isLocal: true, link: null }),
    participant(LENA, 10, { muted: true }),
    participant(AIKO, 20, { link: relayedLink }),
  ];

  it("keeps join order, this device included, as every concept draws it", () => {
    const tiles = voiceTiles(participants, true, nameOf, NO_LINKS);
    expect(tiles.map((tile) => tile.accountId)).toEqual([LENA, AIKO, MERT, LOCAL]);
  });

  it("breaks join-time ties by account and device, so the order never flips", () => {
    const tied = [participant(MERT, 5), participant(AIKO, 5), participant(LENA, 5)];
    expect(voiceJoinOrder(tied).map((item) => item.accountId)).toEqual([MERT, LENA, AIKO].sort());
    expect(voiceJoinOrder([...tied].reverse()).map((item) => item.accountId)).toEqual(
      voiceJoinOrder(tied).map((item) => item.accountId),
    );
  });

  it("marks the devices that share their screen, and nobody by default", () => {
    const tiles = voiceTiles(participants, true, nameOf, NO_LINKS);
    expect(tiles.every((tile) => !tile.live)).toBe(true);
    const sharing = new Set([scopedVoiceDeviceKey(AIKO, `${AIKO.slice(0, 1)}-device`)]);
    const live = voiceTiles(participants, true, nameOf, NO_LINKS, sharing);
    expect(live.filter((tile) => tile.live).map((tile) => tile.accountId)).toEqual([AIKO]);
  });

  it("carries the full name and its first word", () => {
    const [tile] = voiceTiles([participant(MERT, 1)], true, () => "Mert Kaya", NO_LINKS);
    expect(tile?.name).toBe("Mert Kaya");
    expect(tile?.firstName).toBe("Mert");
  });

  it("shows a round trip only where presence measured this device's own link on the same path", () => {
    const links = new Map<string, VoicePeerLink>([
      [MERT, { path: "direct", rttMs: 24 }],
      [AIKO, { path: "direct", rttMs: 60 }],
      [LOCAL, { path: "direct", rttMs: 5 }],
    ]);
    const tiles = voiceTiles(participants, true, nameOf, links);
    const byAccount = new Map(tiles.map((tile) => [tile.accountId, tile]));
    expect(byAccount.get(MERT)?.rttMs).toBe(24);
    // Presence says direct while the voice link is relayed: no number.
    expect(byAccount.get(AIKO)?.rttMs).toBeNull();
    expect(byAccount.get(LOCAL)?.rttMs).toBeNull();
    expect(voiceSlowestRoundTrip(tiles)).toBe(24);
    expect(voiceSlowestRoundTrip(voiceTiles(participants, true, nameOf, NO_LINKS))).toBeNull();
  });

  it("shows no round trip on an account's tiles while two of its devices take part", () => {
    const links = new Map<string, VoicePeerLink>([[MERT, { path: "direct", rttMs: 24 }]]);
    const tiles = voiceTiles(
      [participant(MERT, 1), participant(MERT, 2, { deviceId: "second" })],
      true,
      nameOf,
      links,
    );
    expect(tiles.map((tile) => tile.rttMs)).toEqual([null, null]);
  });
});

describe("the stage's crowd and counts", () => {
  it("keeps the concept's arrangement up to four, rows up to 25, then the compact list", () => {
    expect([0, 1, 4, 5, 25, 26].map(voiceStageCrowd)).toEqual([
      "empty",
      "few",
      "few",
      "grid",
      "grid",
      "list",
    ]);
  });

  it("counts direct and relayed links from the tiles", () => {
    const tiles = voiceTiles(
      [
        participant(LOCAL, 1, { isLocal: true, link: null }),
        participant(MERT, 2),
        participant(AIKO, 3, { link: relayedLink }),
        participant(LENA, 4, { link: { state: "dialing" } }),
      ],
      true,
      nameOf,
      NO_LINKS,
    );
    expect(voiceStageCounts(tiles)).toEqual({ connected: 4, direct: 1, relayed: 1 });
  });

  it("dates the channel from its earliest participant", () => {
    expect(voiceChannelLiveSince([])).toBeNull();
    expect(voiceChannelLiveSince([participant(MERT, 40), participant(LENA, 12)])).toBe(12);
  });

  it("formats the short and the departure-board clock", () => {
    expect(formatVoiceDuration(0)).toBe("0:00");
    expect(formatVoiceDuration(769)).toBe("12:49");
    expect(formatVoiceDuration(4324)).toBe("1:12:04");
    expect(formatVoiceClock(2539)).toBe("00:42:19");
    expect(formatVoiceClock(4324)).toBe("01:12:04");
  });

  it("numbers a voice channel among the Space's voice channels", () => {
    const channel = (channelId: string, channelType: "text" | "voice"): ScopedChannelSummary => ({
      channelId,
      name: channelId,
      mode: "read_write",
      channelType,
      isPrivate: false,
      unreadCount: 0,
      categoryId: null,
      topic: null,
      icon: null,
      pinnedCount: 0,
    });
    const channels = [channel("t1", "text"), channel("v1", "voice"), channel("v2", "voice")];
    expect(voiceChannelNumber(channels, "v2")).toBe("02");
    expect(voiceChannelNumber(channels, "t1")).toBeNull();
  });
});

describe("naming", () => {
  const friend = {
    accountId: MERT,
    state: "accepted" as const,
    requestId: null,
    profile: { displayName: "Mert Kaya", about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1 },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
  const naming = (localName: string | null, people: ScopedVoiceParticipant[] = []) => ({
    localAccountId: LOCAL,
    localName,
    youLabel: "You",
    contacts: [friend],
    memberNames: scopedMemberNames(people),
  });

  it("names this account by its profile on any of its devices, else by its prefix beside the you tag", () => {
    const self = participant(LOCAL, 1, { isLocal: true, displayName: "Card name" });
    const otherDevice = participant(LOCAL, 1, { deviceId: "second", isLocal: false });
    expect(voiceParticipantName(self, naming("Deniz"))).toBe("Deniz");
    expect(voiceParticipantName(otherDevice, naming("Deniz"))).toBe("Deniz");
    expect(voiceParticipantName(self, naming("  ", [self]))).toBe(LOCAL.slice(0, 12));
  });

  it("names a friend by the friend's name, else by the participant's own Space name, else by prefix", () => {
    const mert = participant(MERT, 1, { displayName: "Mert's own card" });
    const lena = participant(LENA, 1, { displayName: "Lena V." });
    const nameless = participant(LENA, 1);
    expect(voiceParticipantName(mert, naming(null, [mert]))).toBe("Mert Kaya");
    expect(voiceParticipantName(lena, naming(null, [lena]))).toBe("Lena V.");
    expect(voiceParticipantName(nameless, naming(null, [nameless]))).toBe(LENA.slice(0, 12));
  });

  it("takes a name's first word and shortens a device id to two groups of four", () => {
    expect(voiceFirstName("  Aiko Tanaka ")).toBe("Aiko");
    expect(voiceFirstName("aaaabbbbcccc")).toBe("aaaabbbbcccc");
    expect(voiceDeviceCode("2b7e-11d0-9f00")).toBe("2B7E\u00b711D0");
    expect(voiceDeviceCode("ab")).toBe("AB");
  });
});

describe("voiceLinkMap", () => {
  const rtt = (ms: number) => `${ms} ms`;
  const MAC = "9f00-mac-device";

  it("draws this device as You and the others by first name, with edges only for real links", () => {
    const tiles = voiceTiles(
      [
        participant(LOCAL, 1, { isLocal: true, link: null }),
        participant(MERT, 2),
        participant(AIKO, 3, { link: relayedLink }),
        participant(LENA, 4, { link: { state: "retrying", reason: "failed" } }),
        participant("e".repeat(64), 5, { link: null }),
      ],
      true,
      () => "Mira Lindqvist",
      NO_LINKS,
    );
    const map = voiceLinkMap(tiles, "You", rtt);
    expect(map.nodes[0]).toEqual({ id: VOICE_SELF_NODE, kind: "self", label: "You" });
    expect(map.nodes.slice(1).every((node) => node.label === "Mira")).toBe(true);
    expect(map.nodes).toHaveLength(5);
    expect(map.edges.map((edge) => [edge.path, edge.live])).toEqual([
      ["direct", true],
      ["relayed", true],
      ["connecting", false],
    ]);
  });

  it("draws a person in the call from several devices as one node, direct if any of its links is", () => {
    const tiles = voiceTiles(
      [
        participant(LOCAL, 1, { isLocal: true, link: null }),
        participant(MERT, 2, { deviceId: "mert-phone", link: relayedLink }),
        participant(MERT, 3, { deviceId: "mert-laptop" }),
        participant(LENA, 4, { deviceId: "lena-phone", link: { state: "dialing" } }),
        participant(LENA, 5, { deviceId: "lena-laptop", link: relayedLink }),
        participant(AIKO, 6, { deviceId: "aiko-phone", link: { state: "dialing" } }),
        participant(AIKO, 7, { deviceId: "aiko-laptop", link: { state: "retrying", reason: "failed" } }),
      ],
      true,
      (item) => (item.accountId === MERT ? "Mert Kaya" : item.accountId === LENA ? "Lena Voss" : "Aiko Tanaka"),
      NO_LINKS,
    );
    const map = voiceLinkMap(tiles, "You", rtt);
    expect(map.nodes.map((node) => [node.id, node.label, node.path])).toEqual([
      [VOICE_SELF_NODE, "You", undefined],
      [MERT, "Mert", "direct"],
      [LENA, "Lena", "relayed"],
      [AIKO, "Aiko", "connecting"],
    ]);
    expect(map.edges.map((edge) => [edge.to, edge.path, edge.live])).toEqual([
      [MERT, "direct", true],
      [LENA, "relayed", true],
      [AIKO, "connecting", false],
    ]);
  });

  it("draws the reader's other device as one of its own devices, by its code, not as a stranger", () => {
    const tiles = voiceTiles(
      [
        participant(LOCAL, 1, { isLocal: true, link: null }),
        participant(LOCAL, 2, { deviceId: MAC, link: relayedLink }),
        participant(MERT, 3),
      ],
      true,
      (item) => (item.accountId === LOCAL ? "Deniz Aydin" : "Mert Kaya"),
      NO_LINKS,
    );
    const map = voiceLinkMap(tiles, "You", rtt);
    expect(map.nodes).toEqual([
      { id: VOICE_SELF_NODE, kind: "self", label: "You" },
      { id: tiles[1].key, kind: "device", label: voiceDeviceCode(MAC), path: "relayed" },
      { id: MERT, kind: "peer", label: "Mert", path: "direct" },
    ]);
    expect(map.edges.map((edge) => [edge.to, edge.path])).toEqual([
      [tiles[1].key, "relayed"],
      [MERT, "direct"],
    ]);
  });

  it("gives each of the reader's other devices a node of its own", () => {
    const tiles = voiceTiles(
      [
        participant(LOCAL, 1, { isLocal: true, link: null }),
        participant(LOCAL, 2, { deviceId: MAC }),
        participant(LOCAL, 3, { deviceId: "1c2d-phone-device" }),
      ],
      true,
      () => "Deniz",
      NO_LINKS,
    );
    const nodes = voiceLinkMap(tiles, "You", rtt).nodes.slice(1);
    expect(nodes.map((node) => node.kind)).toEqual(["device", "device"]);
    expect(new Set(nodes.map((node) => node.id)).size).toBe(2);
    expect(new Set(nodes.map((node) => node.label)).size).toBe(2);
  });

  it("states the round trip in the peer list's words, and none where two devices share one figure", () => {
    const links = new Map<string, VoicePeerLink>([
      [MERT, { path: "direct", rttMs: 24 }],
      [LENA, { path: "direct", rttMs: 31 }],
    ]);
    const tiles = voiceTiles(
      [
        participant(LOCAL, 1, { isLocal: true, link: null }),
        participant(MERT, 2),
        participant(LENA, 3, { deviceId: "lena-phone" }),
        participant(LENA, 4, { deviceId: "lena-laptop" }),
      ],
      true,
      nameOf,
      links,
    );
    const map = voiceLinkMap(tiles, "You", rtt);
    expect(map.nodes.find((node) => node.id === MERT)?.detail).toBe("24 ms");
    expect(map.nodes.find((node) => node.id === LENA)?.detail).toBeUndefined();
    expect(tiles.find((tile) => tile.accountId === MERT)?.rttMs).toBe(24);
  });

  it("counts the people it draws once each, as the stage's counts count their links", () => {
    const tiles = voiceTiles(
      [
        participant(LOCAL, 1, { isLocal: true, link: null }),
        participant(MERT, 2, { deviceId: "mert-phone" }),
        participant(MERT, 3, { deviceId: "mert-laptop", link: relayedLink }),
      ],
      true,
      () => "Mert",
      NO_LINKS,
    );
    const map = voiceLinkMap(tiles, "You", rtt);
    expect(map.nodes.filter((node) => node.kind === "peer")).toHaveLength(1);
    expect(map.edges).toHaveLength(1);
    // The stage counts one direct and one relayed link; the map draws the person once, by the better path.
    expect(voiceStageCounts(tiles)).toMatchObject({ direct: 1, relayed: 1 });
  });
});

describe("presence", () => {
  it("keeps the links of live sessions and who is online", () => {
    const presence = parseVoicePresence({
      members: [
        { accountId: MERT, online: true, lastSeenMs: null, link: { path: "direct", rttMs: 24.4 } },
        { accountId: LENA, online: true, lastSeenMs: null, link: { path: "relayed", rttMs: null } },
        { accountId: AIKO, online: false, lastSeenMs: 5, link: null },
        { accountId: LOCAL, online: true, link: { path: "sideways", rttMs: 3 } },
        { online: true, link: { path: "direct", rttMs: 1 } },
      ],
      sharing: true,
    });
    expect([...presence.links.entries()]).toEqual([
      [MERT, { path: "direct", rttMs: 24 }],
      [LENA, { path: "relayed", rttMs: null }],
    ]);
    expect([...presence.online]).toEqual([MERT, LENA, LOCAL]);
  });

  it("yields nothing for a malformed answer", () => {
    expect(parseVoicePresence(null).links.size).toBe(0);
    expect(parseVoicePresence({ members: "none" }).online.size).toBe(0);
    expect(
      parseVoicePresence({ members: [{ accountId: MERT, link: { path: "direct", rttMs: -3 } }] })
        .links.get(MERT),
    ).toEqual({ path: "direct", rttMs: null });
  });

  it("lists the members online who are neither in the call nor this account", () => {
    const presence = { links: new Map(), online: new Set([MERT, LENA, LOCAL, AIKO]) };
    expect(voiceOthersOnline(presence, [participant(LENA, 1)], LOCAL)).toEqual([MERT, AIKO]);
    expect(voiceOthersOnline(NO_VOICE_PRESENCE, [], LOCAL)).toEqual([]);
  });
});
