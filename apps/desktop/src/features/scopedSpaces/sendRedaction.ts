// The send boundary's privacy rule (#220, G0; send queue invariant 4). The native author rewrites a
// private channel's name to "#…" only where a reference spans it (`hub-app`'s `author_text_refs`),
// so every channel text message's references are completed here -- when its intent is kept
// (`scopedSendDurability`) and when it is sent (`sendScoped`) -- by one rule: every "#name" of a
// private channel this reader sees that no reference covers gets one. Picked spans stay as they are.
// Before a "#name" no span covers goes out, the Space's channel list is read if it is not known
// yet; a send it cannot be checked against waits (a transient refusal the queue retries).
//
// Linear in the text and the references: the references are walked once in order, and channel
// names are looked up by length in an index (G0 finding 6).

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { SpaceReference } from "../../state/sendIntents";

type ChannelFacts = Pick<ScopedChannelSummary, "channelId" | "name" | "channelType" | "isPrivate">;

const WORD_CHARACTER = /[\p{L}\p{N}_-]/u;
/** A "#" after these is inside an address or path, not a mention (`channelModel.ts`). */
const NOT_BEFORE = /[\p{L}\p{N}_./:-]/u;

/** The "#" positions that could open a mention, each with the end of the reference covering it, if any. */
function* openHashes(text: string, references: readonly SpaceReference[]) {
  const ordered = references.length < 2 ? references : [...references].sort((left, right) => left.start - right.start);
  let next = 0;
  for (let at = text.indexOf("#"); at >= 0; at = text.indexOf("#", at + 1)) {
    while (next < ordered.length && ordered[next]!.end <= at) next += 1;
    const reference = ordered[next];
    if (reference !== undefined && reference.start <= at) continue;
    if (at > 0 && NOT_BEFORE.test(text[at - 1]!)) continue;
    // The next reference's start bounds the name a span may claim here.
    yield { at, limit: reference?.start ?? text.length };
  }
}

/** Whether `text` has a "#name" no reference covers: only then does the channel list matter. */
export function hasUncoveredChannelName(text: string, references: readonly SpaceReference[]): boolean {
  for (const { at } of openHashes(text, references)) {
    if (WORD_CHARACTER.test(text[at + 1] ?? "")) return true;
  }
  return false;
}

/** `references` and a channel reference for every uncovered "#name" of a private text channel, ascending. */
export function withPrivateChannelSpans(
  text: string,
  references: readonly SpaceReference[],
  channels: readonly ChannelFacts[],
): SpaceReference[] {
  const byName = new Map<string, ChannelFacts>();
  for (const channel of channels) {
    if (channel.isPrivate && channel.name.length > 0 && !byName.has(channel.name)) byName.set(channel.name, channel);
  }
  const lengths = [...new Set([...byName.keys()].map((name) => name.length))].sort((left, right) => right - left);
  const added: SpaceReference[] = [];
  if (lengths.length > 0) {
    let skipUntil = -1;
    for (const { at, limit } of openHashes(text, references)) {
      if (at < skipUntil) continue;
      for (const length of lengths) {
        const end = at + 1 + length;
        if (end > limit) continue;
        const channel = byName.get(text.slice(at + 1, end));
        if (channel === undefined || WORD_CHARACTER.test(text[end] ?? "")) continue;
        added.push({ start: at, end, kind: "channel", id: channel.channelId });
        skipUntil = end;
        break;
      }
    }
  }
  if (added.length === 0) return [...references];
  return [...references, ...added].sort((left, right) => left.start - right.start);
}

export interface ChannelSource {
  /** The Space's channels as last read, or null while they are not known. */
  known(spaceId: string): readonly ChannelFacts[] | null;
  /** Reads them now. */
  load(spaceId: string): Promise<void>;
}

/** The refusal a send gets while its channel list cannot be read: the queue tries it again. */
export const CHANNELS_UNKNOWN = { code: "scoped_busy" } as const;

/**
 * The references a channel text goes out with: completed by the rule above. Reads the channel list
 * first when the text names a channel no span covers and the list is not known; rejects with
 * `CHANNELS_UNKNOWN` when it still is not.
 */
export async function redactReferences(
  spaceId: string,
  text: string,
  references: readonly SpaceReference[],
  source: ChannelSource,
): Promise<SpaceReference[]> {
  if (!hasUncoveredChannelName(text, references)) return [...references];
  let channels = source.known(spaceId);
  if (channels === null) {
    await source.load(spaceId).catch(() => undefined);
    channels = source.known(spaceId);
  }
  if (channels === null) throw CHANNELS_UNKNOWN;
  return withPrivateChannelSpans(text, references, channels);
}
