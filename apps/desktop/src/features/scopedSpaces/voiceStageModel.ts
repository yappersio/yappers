// Pure view model of the voice stage (design-system 10.3, plan 7.11): the
// tiles of a voice channel's participants in join order, their state chip
// and path line, how crowded the stage is, the counts, the voice session's
// link map, the channel's "live since", the members presence says are online
// but not in the call, and the per-member facts `scoped_space_presence`
// answers. No React, store or bridge calls: plain functions over what the
// voice and presence commands already returned.
//
// Honesty (design-system Appendix B): a tile says only what a real voice
// event or command proved. Speaking comes from the speaking set, and only
// while this device has media in the channel; muted and deafened from
// presence flags; the path from this device's own voice link; a round-trip
// time only when presence measured this device's own live session with that
// account, never one person's latency to another.

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import type { LinkEdge, LinkNode, LinkPath } from "../../shared/theme/decorSlots";

import { scopedAccountIdPrefix } from "./scopedSpaceViewModel";
import { scopedAuthor, type ScopedAuthorNaming } from "./scopedTimelineAdapter";
import { scopedVoiceDeviceKey } from "./scopedVoiceModel";

/**
 * What a tile's state chip says without the speaking set, in order of
 * precedence: a deafened device is always muted too. `listening` is an
 * unmuted participant this device hears (joined, with media); `present` is
 * one whose speaking this device cannot know (not joined, or no media), so
 * it is called neither speaking nor listening.
 */
export type VoiceTileBaseState = "deafened" | "muted" | "listening" | "present";

/** The chip once the speaking set is applied: a listening participant who speaks is `speaking`. */
export type VoiceTileState = VoiceTileBaseState | "speaking";

/**
 * A tile's path line: `self` for this device, the link's standing for a
 * participant this device has media with, `none` where it has no link to
 * show (not joined, or a path the backend could not classify).
 */
export type VoiceTilePath = "self" | "direct" | "relayed" | "connecting" | "reconnecting" | "none";

/** This device's measured link to one account, as `scoped_space_presence` reports it. */
export interface VoicePeerLink {
  path: "direct" | "relayed" | "unknown";
  rttMs: number | null;
}

/** What one `scoped_space_presence` answer says that the voice screens use. */
export interface VoicePresence {
  links: ReadonlyMap<string, VoicePeerLink>;
  /** The accounts presence reports online. */
  online: ReadonlySet<string>;
}

export const NO_VOICE_PRESENCE: VoicePresence = { links: new Map(), online: new Set() };

const NOBODY_LIVE: ReadonlySet<string> = new Set();

export interface VoiceTileModel {
  video: boolean;
  /** `scopedVoiceDeviceKey`: one tile per participant device. */
  key: string;
  accountId: string;
  deviceId: string;
  name: string;
  /** The name's first word, which some dialects print (the concepts' cards and maps). */
  firstName: string;
  isLocal: boolean;
  baseState: VoiceTileBaseState;
  muted: boolean;
  deafened: boolean;
  path: VoiceTilePath;
  /** The round trip of this device's own session with the account, only on a direct or relayed tile. */
  rttMs: number | null;
  /** Since when it takes part as far as this device knows, in Unix milliseconds. */
  sinceMs: number;
  /** The local account blocked it (plan slice S40): shown with a notice, never played. */
  blocked: boolean;
  /** It shares its screen (T13): the LIVE badge, and Watch. */
  live: boolean;
}

/** Beyond this many participants the stage lists them compactly instead of drawing tiles (10.3). */
export const VOICE_STAGE_MAX_TILES = 25;

/** Up to this many the stage keeps its concept's exact arrangement; past it, rows of at most this many. */
export const VOICE_STAGE_ROW = 4;

export function voiceTileBaseState(
  participant: ScopedVoiceParticipant,
  speakingKnown: boolean,
): VoiceTileBaseState {
  if (participant.deafened) return "deafened";
  if (participant.muted) return "muted";
  return speakingKnown ? "listening" : "present";
}

export function voiceTileState(base: VoiceTileBaseState, speaking: boolean): VoiceTileState {
  return base === "listening" && speaking ? "speaking" : base;
}

export function voiceTilePath(participant: ScopedVoiceParticipant): VoiceTilePath {
  if (participant.isLocal) return "self";
  const link = participant.link;
  if (link === null) return "none";
  switch (link.state) {
    case "dialing":
    case "awaiting_peer":
      return "connecting";
    case "retrying":
      return "reconnecting";
    case "connected":
      return link.path === "unknown" ? "none" : link.path;
  }
}

/** The first word of a name, as the concepts' cards and link maps print it. */
export function voiceFirstName(name: string): string {
  const trimmed = name.trim();
  const space = trimmed.search(/\s/);
  return space === -1 ? trimmed : trimmed.slice(0, space);
}

/** Join order: who took part first comes first; ties by account, then device, so the order is stable. */
export function voiceJoinOrder(
  participants: readonly ScopedVoiceParticipant[],
): ScopedVoiceParticipant[] {
  return [...participants].sort(
    (left, right) =>
      left.sinceMs - right.sinceMs ||
      left.accountId.localeCompare(right.accountId) ||
      left.deviceId.localeCompare(right.deviceId),
  );
}

/**
 * The tiles in join order, as every concept draws them, so a speaker change
 * or this device's own join never reorders anyone else. `speakingKnown` says
 * whether the speaking set covers this channel (this device is in it with
 * media); `nameOf` names an account; `links` is presence's per-account link
 * facts (empty when unknown). `live` holds the device keys that share their screen (T13,
 * `screenShare/streamersStore.ts`; nobody by default). The speaking set itself is not part of the
 * model: each tile reads its own flag, so one speaker change renders one tile.
 */
export function voiceTiles(
  participants: readonly ScopedVoiceParticipant[],
  speakingKnown: boolean,
  nameOf: (participant: ScopedVoiceParticipant) => string,
  links: ReadonlyMap<string, VoicePeerLink>,
  live: ReadonlySet<string> = NOBODY_LIVE,
): VoiceTileModel[] {
  // Presence measures one session per account: with two of its devices in the call, which
  // device the number belongs to is unknown, so neither tile shows it.
  const devices = new Map<string, number>();
  for (const participant of participants) {
    devices.set(participant.accountId, (devices.get(participant.accountId) ?? 0) + 1);
  }
  return voiceJoinOrder(participants).map((participant) => {
    const path = voiceTilePath(participant);
    const link = links.get(participant.accountId);
    const rttMs =
      (path === "direct" || path === "relayed") &&
      link !== undefined &&
      link.path === path &&
      devices.get(participant.accountId) === 1
        ? link.rttMs
        : null;
    const name = nameOf(participant);
    const key = scopedVoiceDeviceKey(participant.accountId, participant.deviceId);
    return {
      key,
      video: participant.video,
      accountId: participant.accountId,
      deviceId: participant.deviceId,
      name,
      firstName: voiceFirstName(name),
      isLocal: participant.isLocal,
      baseState: voiceTileBaseState(participant, speakingKnown),
      muted: participant.muted,
      deafened: participant.deafened,
      path,
      rttMs,
      sinceMs: participant.sinceMs,
      blocked: participant.blocked,
      live: live.has(key),
    };
  });
}

/**
 * How the stage arranges its participants: `few` keeps the concept's exact
 * geometry (one to four), `grid` rows of at most four at the concept's card
 * size (five to 25), `list` the compact list past 25, `empty` the empty state.
 */
export type VoiceStageCrowd = "empty" | "few" | "grid" | "list";

export function voiceStageCrowd(count: number): VoiceStageCrowd {
  if (count === 0) return "empty";
  if (count <= VOICE_STAGE_ROW) return "few";
  return count > VOICE_STAGE_MAX_TILES ? "list" : "grid";
}

export interface VoiceStageCounts {
  connected: number;
  direct: number;
  relayed: number;
}

export function voiceStageCounts(tiles: readonly VoiceTileModel[]): VoiceStageCounts {
  let direct = 0;
  let relayed = 0;
  for (const tile of tiles) {
    if (tile.path === "direct") direct += 1;
    else if (tile.path === "relayed") relayed += 1;
  }
  return { connected: tiles.length, direct, relayed };
}

/** The slowest measured round trip among the call's links: what the call's latency is bound by. */
export function voiceSlowestRoundTrip(tiles: readonly VoiceTileModel[]): number | null {
  let slowest: number | null = null;
  for (const tile of tiles) {
    if (tile.rttMs !== null && (slowest === null || tile.rttMs > slowest)) slowest = tile.rttMs;
  }
  return slowest;
}

/** The earliest `sinceMs` among the participants: how long the channel has been live as far as this device knows. */
export function voiceChannelLiveSince(
  participants: readonly ScopedVoiceParticipant[],
): number | null {
  let since: number | null = null;
  for (const participant of participants) {
    if (since === null || participant.sinceMs < since) since = participant.sinceMs;
  }
  return since;
}

/** The voice channel's number among the Space's voice channels, in list order, two digits ("01"). */
export function voiceChannelNumber(
  channels: readonly ScopedChannelSummary[],
  channelId: string,
): string | null {
  const index = channels
    .filter((channel) => channel.channelType === "voice")
    .findIndex((channel) => channel.channelId === channelId);
  return index === -1 ? null : String(index + 1).padStart(2, "0");
}

/**
 * The members presence reports online who are not in the call and are not
 * this account, in the order presence listed them.
 */
export function voiceOthersOnline(
  presence: VoicePresence,
  participants: readonly ScopedVoiceParticipant[],
  localAccountId: string,
): string[] {
  const inCall = new Set(participants.map((participant) => participant.accountId));
  return [...presence.online].filter(
    (accountId) => accountId !== localAccountId && !inCall.has(accountId),
  );
}

/** A Unix timestamp as a `performance.now()`-relative start for the voice clocks. */
export function monotonicSince(unixMs: number): number {
  return performance.now() - Math.max(0, Date.now() - unixMs);
}

/** "12:04" under an hour, "1:02:07" from there on. */
export function formatVoiceDuration(totalSeconds: number): string {
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  const mm = String(minutes).padStart(hours > 0 ? 2 : 1, "0");
  const ss = String(seconds).padStart(2, "0");
  return hours > 0 ? `${hours}:${mm}:${ss}` : `${mm}:${ss}`;
}

/** Always "HH:MM:SS", as the departure boards and the Relay header print it ("00:42:19"). */
export function formatVoiceClock(totalSeconds: number): string {
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  return [hours, minutes, seconds].map((part) => String(part).padStart(2, "0")).join(":");
}

/**
 * A tile's name: this account's profile name on any of its devices, else
 * its id prefix (the tile's own "you" tag says whose it is); anyone else as
 * every Space view names a person (`scopedAuthor`: a friend's name, the
 * participant's own Space name, else the id prefix).
 */
export function voiceParticipantName(
  participant: ScopedVoiceParticipant,
  naming: ScopedAuthorNaming,
): string {
  if (participant.isLocal || participant.accountId === naming.localAccountId) {
    const own = naming.localName?.trim() ?? "";
    return own.length > 0 ? own : scopedAccountIdPrefix(participant.accountId);
  }
  return scopedAuthor(participant.accountId, naming).name;
}

/**
 * A device's short code for a tile's corner ("2B7E.11D0" in Relay's
 * dialect): the first eight characters of its id that are letters or
 * digits, upper-cased, in two groups of four.
 */
export function voiceDeviceCode(deviceId: string): string {
  const compact = deviceId.replace(/[^0-9a-z]/gi, "").slice(0, 8).toUpperCase();
  return compact.length > 4 ? `${compact.slice(0, 4)}\u00b7${compact.slice(4)}` : compact;
}

/** The id of this device's own node in the voice link map. */
export const VOICE_SELF_NODE = "self";

function linkPathOf(path: VoiceTilePath): LinkPath | null {
  switch (path) {
    case "direct":
      return "direct";
    case "relayed":
      return "relayed";
    case "connecting":
    case "reconnecting":
      return "connecting";
    case "self":
    case "none":
      return null;
  }
}

/** A direct link beats a relayed one, and any connected link beats one still opening. */
const LINK_PATH_ORDER: readonly LinkPath[] = ["direct", "relayed", "connecting"];

/**
 * The voice session's link map (the pack's `LinkMap` slot): this device
 * (`selfLabel`, "You"), one node per other person in the call, labelled by
 * first name as the concepts label them, and one device node per other
 * device of this account in the call, labelled by its device code (it is the
 * reader's own, not a stranger). A person in the call from several devices is
 * one node, direct if any of its links is. An edge only where this device has
 * a voice link, live (it may pulse) only once that link connected. `rtt`
 * words a round trip as the session's peer list does.
 */
export function voiceLinkMap(
  tiles: readonly VoiceTileModel[],
  selfLabel: string,
  rtt: (ms: number) => string,
): { nodes: LinkNode[]; edges: LinkEdge[] } {
  const nodes: LinkNode[] = [{ id: VOICE_SELF_NODE, kind: "self", label: selfLabel }];
  const edges: LinkEdge[] = [];
  const own = tiles.find((tile) => tile.isLocal)?.accountId ?? null;
  const groups = new Map<string, { device: boolean; tiles: VoiceTileModel[] }>();
  for (const tile of tiles) {
    if (tile.isLocal) continue;
    const device = tile.accountId === own;
    const id = device ? tile.key : tile.accountId;
    const group = groups.get(id) ?? { device, tiles: [] };
    group.tiles.push(tile);
    groups.set(id, group);
  }
  for (const [id, group] of groups) {
    const paths = group.tiles.flatMap((tile) => linkPathOf(tile.path) ?? []);
    const path = LINK_PATH_ORDER.find((candidate) => paths.includes(candidate)) ?? null;
    const first = group.tiles[0];
    const node: LinkNode = {
      id,
      kind: group.device ? "device" : "peer",
      label: group.device ? voiceDeviceCode(first.deviceId) : first.firstName,
    };
    if (path !== null) node.path = path;
    // `rttMs` is already null for a person in the call from several devices (`voiceTiles`).
    if (first.rttMs !== null) node.detail = rtt(first.rttMs);
    nodes.push(node);
    if (path !== null) {
      edges.push({ from: VOICE_SELF_NODE, to: id, path, live: path !== "connecting" });
    }
  }
  return { nodes, edges };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parsePeerLink(value: unknown): VoicePeerLink | null {
  if (!isRecord(value)) return null;
  const path = value.path;
  if (path !== "direct" && path !== "relayed" && path !== "unknown") return null;
  const rtt = value.rttMs;
  const rttMs =
    typeof rtt === "number" && Number.isFinite(rtt) && rtt >= 0 ? Math.round(rtt) : null;
  return { path, rttMs };
}

/**
 * The facts of a `scoped_space_presence` answer the voice screens use: the
 * link of each member this device has a live session with, and who is
 * online. A malformed answer or row yields nothing for it, never a guess.
 */
export function parseVoicePresence(value: unknown): VoicePresence {
  const links = new Map<string, VoicePeerLink>();
  const online = new Set<string>();
  if (!isRecord(value) || !Array.isArray(value.members)) return { links, online };
  for (const member of value.members) {
    if (!isRecord(member) || typeof member.accountId !== "string" || member.accountId === "") {
      continue;
    }
    if (member.online === true) online.add(member.accountId);
    const link = parsePeerLink(member.link);
    if (link !== null) links.set(member.accountId, link);
  }
  return { links, online };
}
