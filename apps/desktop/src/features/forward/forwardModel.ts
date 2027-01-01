// Forwarding (Telegram-like), pure: what a message offers to forward, the chats it may go to, the
// picker's search and choice, and how a run went. A forward is a NEW message of the forwarder in
// each chosen chat: the same text, the same files re-shared from this device's own copies under
// the target's encryption, a sticker sent again as a sticker. It wears a display-only
// "Forwarded" label (a signed even field of the message), never the original author or chat.
// Polls, mini apps (Yapps), GIFs and messages this device cannot read are not forwarded.

import { matchRange } from "../../shared/ui/primitive/HubCombobox";

/** The most chats one forward goes to. */
export const FORWARD_TARGET_LIMIT = 10;

/** One file of the forwarded message, as its source chat names it. */
export type ForwardFile =
  | {
      kind: "space";
      spaceId: string;
      channelId: string;
      createOperationId: string;
      originOperationId: string;
      fileName: string;
      mediaType: string;
      plaintextBytes: number;
      /** This device holds the file's plaintext (its own upload or a download). */
      available: boolean;
    }
  | {
      kind: "dm";
      peerAccountId: string;
      deliveryId: string;
      contentId: string;
      fileName: string;
      mediaType: string;
      plaintextBytes: number;
      available: boolean;
    };

/** Where the sticker's bytes are read from when the message is one sticker. */
export type ForwardStickerSource =
  | { kind: "space"; spaceId: string; channelId: string; createOperationId: string; title: string }
  | { kind: "dm"; peerAccountId: string; deliveryId: string; title: string };

/** What one forward carries: text (a caption when there are files), files, or one sticker. */
export interface ForwardPayload {
  text: string;
  files: readonly ForwardFile[];
  sticker: ForwardStickerSource | null;
}

/** What a message is, as far as forwarding cares. */
export interface ForwardableFacts {
  /** The message reads here and is not deleted, pending, locked or unreadable. */
  readable: boolean;
  /** A poll, a mini app (Yapp), a GIF, or a bot's command or rich card. */
  special: boolean;
  text: string | null;
  files: readonly ForwardFile[];
  sticker: ForwardStickerSource | null;
}

/** The payload a message forwards, or `null` when Forward is not offered on it. */
export function forwardPayload(facts: ForwardableFacts): ForwardPayload | null {
  if (!facts.readable || facts.special) return null;
  if (facts.sticker !== null) return { text: "", files: [], sticker: facts.sticker };
  const text = facts.text ?? "";
  if (text.trim().length === 0 && facts.files.length === 0) return null;
  return { text, files: facts.files, sticker: null };
}

/**
 * Whether a forward carries a file (its files, or a sticker's one WebP): a Space channel then
 * takes it only from a reader who holds `attach_files` there.
 */
export function forwardNeedsAttach(payload: ForwardPayload): boolean {
  return payload.files.length > 0 || payload.sticker !== null;
}

/** The files a forward needs this device to download first. */
export function missingFiles(payload: ForwardPayload): ForwardFile[] {
  return payload.files.filter((file) => !file.available);
}

/** A chat a forward may go to. `group` marks a group chat's one text channel. */
export type ForwardTarget =
  | { kind: "dm"; peerAccountId: string; name: string }
  | { kind: "channel"; spaceId: string; channelId: string; name: string; spaceName: string; group: boolean };

/** One stable key per chat. */
export function targetKey(target: ForwardTarget): string {
  return target.kind === "dm" ? `dm:${target.peerAccountId}` : `channel:${target.spaceId}:${target.channelId}`;
}

/** The text the search matches a chat by: a person's or group's name, or "channel space". */
export function targetSearchText(target: ForwardTarget): string {
  return target.kind === "channel" && !target.group ? `${target.name} ${target.spaceName}` : target.name;
}

/** The chats whose name the search matches, in their order; an empty query keeps every one. */
export function searchTargets(targets: readonly ForwardTarget[], query: string): ForwardTarget[] {
  const wanted = query.trim();
  if (wanted === "") return [...targets];
  return targets.filter((target) => matchRange(targetSearchText(target), wanted) !== null);
}

/** The picker's sections in the order it shows them: people, groups, then each Space. */
export interface ForwardSection {
  key: string;
  kind: "people" | "groups" | "space";
  /** The Space's name for a Space section. */
  title: string;
  targets: ForwardTarget[];
}

export function forwardSections(targets: readonly ForwardTarget[]): ForwardSection[] {
  const people = targets.filter((target) => target.kind === "dm");
  const groups = targets.filter((target) => target.kind === "channel" && target.group);
  const spaces = new Map<string, ForwardSection>();
  for (const target of targets) {
    if (target.kind !== "channel" || target.group) continue;
    const section = spaces.get(target.spaceId) ?? { key: `space:${target.spaceId}`, kind: "space" as const, title: target.spaceName, targets: [] };
    section.targets.push(target);
    spaces.set(target.spaceId, section);
  }
  return [
    ...(people.length === 0 ? [] : [{ key: "people", kind: "people" as const, title: "", targets: people }]),
    ...(groups.length === 0 ? [] : [{ key: "groups", kind: "groups" as const, title: "", targets: groups }]),
    ...spaces.values(),
  ];
}

/**
 * `chosen` with `target` ticked or unticked. Ticking past the limit changes nothing and says so
 * (`limited`), so the picker can tell the reader why the box did not tick.
 */
export function toggleTarget(
  chosen: readonly ForwardTarget[],
  target: ForwardTarget,
  ticked: boolean,
  limit = FORWARD_TARGET_LIMIT,
): { chosen: ForwardTarget[]; limited: boolean } {
  const key = targetKey(target);
  const without = chosen.filter((entry) => targetKey(entry) !== key);
  if (!ticked) return { chosen: without, limited: false };
  if (without.length !== chosen.length) return { chosen: [...chosen], limited: false };
  if (chosen.length >= limit) return { chosen: [...chosen], limited: true };
  return { chosen: [...chosen, target], limited: false };
}

/** The chat a message comes from, which the picker does not offer back. */
export function isSourceChat(target: ForwardTarget, source: { kind: "dm"; peerAccountId: string } | { kind: "channel"; spaceId: string; channelId: string }): boolean {
  if (source.kind === "dm") return target.kind === "dm" && target.peerAccountId === source.peerAccountId;
  return target.kind === "channel" && target.spaceId === source.spaceId && target.channelId === source.channelId;
}

/** How one chat's forward went. */
export type ForwardOutcome = { target: ForwardTarget; ok: true } | { target: ForwardTarget; ok: false; errorCode: string };

export function failedForwards(outcomes: readonly ForwardOutcome[]) {
  return outcomes.filter((outcome): outcome is Extract<ForwardOutcome, { ok: false }> => !outcome.ok);
}

/** The toast a run ends with: everything sent, some failed, or nothing sent. */
export function forwardSummary(outcomes: readonly ForwardOutcome[]): { tone: "positive" | "danger"; kind: "sent" | "partly" | "failed"; sent: number; failed: number } {
  const failed = outcomes.filter((outcome) => !outcome.ok).length;
  const sent = outcomes.length - failed;
  if (failed === 0) return { tone: "positive", kind: "sent", sent, failed };
  return { tone: "danger", kind: sent === 0 ? "failed" : "partly", sent, failed };
}
