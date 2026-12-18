/**
 * The `gallery-link-maps` page (test round 1, the peer link maps): the applied
 * look's `LinkMap` in the states that matter, each drawn from the same pure
 * functions the app feeds it with -- a Space's Peers map (`peerLinkMap`, over
 * member views) mixed, alone, with 20 and with 50 people online; a voice
 * session with the reader's own laptop in the call (`voiceLinkMap`); the
 * device maps (`deviceLinkMap`). Every look draws the same data in its own
 * style, so one shot per look shows all of them. No backend stands behind it.
 * Non-ASCII text is written as escapes so this file stays ASCII.
 */

import { useEffect, useMemo, type CSSProperties } from "react";
import { useStore } from "zustand";

import type { DeviceSnapshot } from "../../bridge/backend";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { deviceDisplayName, deviceLinkMap } from "../../features/devices/deviceModel";
import type { MemberPath, MemberView } from "../../features/scopedSpaces/memberSections";
import { peerLinkMap } from "../../features/scopedSpaces/peerLinkMap";
import { PLAIN_MEMBER_LOOK } from "../../features/scopedSpaces/roleLookModel";
import { voiceLinkMap, voiceTiles } from "../../features/scopedSpaces/voiceStageModel";
import { useI18n } from "../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { useDecor, type LinkEdge, type LinkNode } from "../../shared/theme/decorSlots";
import { loadPackKits } from "../../shared/theme/packRegistry";

const page: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fill, minmax(300px, 1fr))",
  gap: 28,
  padding: 24,
  background: "var(--hub-surface-page, transparent)",
  color: "var(--hub-text-primary, inherit)",
  font: "var(--hub-type-caption)",
};

// -- Space views -------------------------------------------------------------

interface Person {
  name: string;
  path?: "direct" | "relayed";
  rttMs?: number;
  online?: boolean;
}

let counter = 0;

function view(person: Person): MemberView {
  counter += 1;
  const accountId = counter.toString(16).padStart(64, "0");
  const online = person.online !== false;
  const path: MemberPath | null = online ? (person.path ?? null) : null;
  return {
    accountId,
    name: person.name,
    nameKind: "contact",
    isLocal: false,
    isOwner: false,
    isAdmin: false,
    roles: [],
    look: PLAIN_MEMBER_LOOK,
    presence: online ? "online" : "offline",
    lastSeenMs: null,
    path,
    rttMs: path === null ? null : (person.rttMs ?? null),
    activity: null,
    member: {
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
    },
  };
}

const MIXED: Person[] = [
  { name: "Aiko Tanaka", path: "direct", rttMs: 37 },
  { name: "Kenji Sato", path: "direct", rttMs: 15 },
  { name: "Elif Y\u0131ld\u0131z", path: "direct", rttMs: 78 },
  { name: "Sofia Rossi", path: "relayed", rttMs: 140 },
  { name: "Mert Kaya" },
  { name: "Noah", online: false },
];

const NAMES = [
  "Zeynep \u00c7elik",
  "Maximilian-Alexander Featherstonehaugh",
  "Haruto Watanabe",
  "H\u00fcsn\u00fc Karaa\u011fa\u00e7l\u0131o\u011flu",
  "\u6771\u4eac\u592a\u90ce \u5c71\u7530",
  "Matthias Hoffmann",
  "\u00c6gir \u00de\u00f3rsd\u00f3ttir",
  "Chidinma Adeyemi",
  "Ji-hoon Kim",
  "Beatriz Costa",
  "Priya Bennett",
  "0e1eedbf0d1e",
  "Freya Bennett",
  "S\u014dta Watanabe",
  "Camila Herrera",
  "Ngozi Adeyemi",
  "Seo-yeon Kim",
  "Diego Herrera",
  "Nadia Bennett",
  "Bur\u00e7in \u00c7elik",
  "Lukas Hoffmann",
  "Ines Costa",
  "Rin Watanabe",
  "Folake Adeyemi",
  "Marcus Bennett",
  "Annika Hoffmann",
  "Tiago Costa",
  "Yui Watanabe",
  "Min-jun Kim",
  "Mateo Herrera",
  "Emeka Adeyemi",
  "Theo Bennett",
  "Ha-eun Kim",
  "Sof\u00eda Herrera",
];

/** `count` people online: the first quarter direct, the next few relayed, the rest with no session. */
function crowd(count: number): Person[] {
  return Array.from({ length: count }, (_unused, index): Person => {
    const name = NAMES[index % NAMES.length];
    if (index < Math.ceil(count * 0.35)) return { name, path: "direct", rttMs: 9 + index * 7 };
    if (index < Math.ceil(count * 0.35) + Math.ceil(count * 0.12)) return { name, path: "relayed", rttMs: 96 + index * 11 };
    return { name };
  });
}

// -- Voice and devices ---------------------------------------------------------

const LOCAL = "a".repeat(64);
const MERT = "b".repeat(64);
const LENA = "c".repeat(64);
const AIKO = "d".repeat(64);

function participant(
  accountId: string,
  deviceId: string,
  overrides: Partial<ScopedVoiceParticipant> = {},
): ScopedVoiceParticipant {
  return { video: false,
    accountId,
    displayName: null,
    deviceId,
    muted: false,
    deafened: false,
    sinceMs: 1,
    isLocal: false,
    blocked: false,
    link: { state: "connected", path: "direct", initiator: true },
    ...overrides,
  };
}

const NAMES_BY_ACCOUNT: Record<string, string> = {
  [LOCAL]: "Deniz Aydin",
  [MERT]: "Mert Kaya",
  [LENA]: "Lena Voss",
  [AIKO]: "Aiko Tanaka",
};

/** A device id that looks like one: 64 hex characters, none of them a run of zeros. */
function deviceId(seed: number): string {
  return Array.from({ length: 8 }, (_unused, part) =>
    Math.imul(seed + part * 977, 2654435761).toString(16).padStart(8, "0").slice(-8),
  ).join("");
}

/** A device the account lists and nothing more is known of. */
function listedDevice(
  id: string,
  deviceGeneration: number,
  status: DeviceSnapshot["status"],
  isLocal: boolean,
): DeviceSnapshot {
  return {
    deviceId: id,
    deviceGeneration,
    status,
    isLocal,
    irohEndpointId: null,
    name: null,
    platform: null,
    addedAtMs: null,
    lastActiveAtMs: null, unused: false, unseenSinceRestore: false, inactive: false,
  };
}

const DEVICES: DeviceSnapshot[] = [
  listedDevice("a".repeat(64), 1, "active", true),
  listedDevice(deviceId(11), 2, "active", false),
  listedDevice(deviceId(23), 1, "inactive", false),
  listedDevice(deviceId(37), 1, "conflict", false),
  listedDevice(deviceId(41), 3, "revoked", false),
];

interface MapSet {
  id: string;
  title: string;
  nodes: LinkNode[];
  edges: LinkEdge[];
}

export function LinkMapsSection() {
  const experience = useStore(appliedAppearanceStore, (state) => state.effective.experience);
  useEffect(() => {
    void loadPackKits(experience);
  }, [experience]);
  const LinkMap = useDecor("LinkMap");
  const { messages } = useI18n();
  const sets = useMemo((): MapSet[] => {
    const labels = { you: messages.spaceAdmin.you, rtt: messages.spaceAdmin.rtt };
    const peers = (title: string, id: string, people: Person[]): MapSet => {
      const map = peerLinkMap(people.map(view), labels);
      return { id, title, ...map };
    };
    const tiles = voiceTiles(
      [
        participant(LOCAL, "a-device", { isLocal: true, link: null }),
        participant(AIKO, "aiko-phone", { sinceMs: 2 }),
        participant(MERT, "mert-phone", { sinceMs: 3, link: { state: "connected", path: "relayed", initiator: false } }),
        participant(MERT, "mert-laptop", { sinceMs: 4 }),
        participant(LENA, "lena-phone", { sinceMs: 5, link: { state: "dialing" } }),
        participant(LOCAL, "9f00-mac-device", { sinceMs: 6, link: { state: "connected", path: "relayed", initiator: false } }),
      ],
      true,
      (item) => NAMES_BY_ACCOUNT[item.accountId] ?? "",
      new Map([[AIKO, { path: "direct" as const, rttMs: 24 }]]),
    );
    const voice = voiceLinkMap(tiles, messages.voice.you, messages.voice.rttShort);
    const devices = (list: DeviceSnapshot[]) =>
      deviceLinkMap(list, messages.devices.localDevice, (device) =>
        deviceDisplayName(device, list, messages.devices));
    return [
      peers("A Space: mixed direct, relayed and no session", "mixed", MIXED),
      peers("A Space: nobody reachable", "alone", MIXED.map((person) => ({ ...person, online: false }))),
      peers("A Space: 20 people online", "twenty", crowd(20)),
      peers("A Space: 34 people online (of 50)", "fifty", crowd(34)),
      { id: "voice", title: "A call: one person from two devices, and your laptop", ...voice },
      { id: "devices", title: "Your devices (one revoked)", ...devices(DEVICES) },
      { id: "devices-two", title: "Your devices (two)", ...devices(DEVICES.slice(0, 2)) },
      { id: "devices-alone", title: "Only this device", ...devices(DEVICES.slice(0, 1)) },
    ];
  }, [messages]);
  return (
    <main data-gallery="link-maps" style={page}>
      {sets.map((set) => (
        <section key={set.id} data-gallery-map={set.id}>
          <h2 data-type="section-label" style={{ margin: "0 0 8px" }}>{set.title}</h2>
          <LinkMap nodes={set.nodes} edges={set.edges} focusId={set.nodes[0]?.id} />
        </section>
      ))}
    </main>
  );
}
