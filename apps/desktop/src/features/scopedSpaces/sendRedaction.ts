// The native author only rewrites usable channel spans. Keep picked IDs
// across renames, and resolve every other #name before it can leave.
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { SendIntentError, type SpaceReference } from "../../state/sendIntents";

type ChannelFacts = Pick<ScopedChannelSummary, "channelId" | "name" | "channelType" | "isPrivate">;
const WORD_CHARACTER = /[\p{L}\p{N}_-]/u;
const encoder = new TextEncoder();

// Match TextRef::fits at the native boundary. In particular, a stale picker
// range crossing a hash is not evidence that the name will be redacted.
function fits(text: string, ref: SpaceReference): boolean {
  const max = ref.kind === "member" ? 129 : 101;
  return ref.start >= 0 && ref.end <= text.length && ref.end - ref.start >= 2 && ref.end - ref.start <= max
    && text[ref.start] === (ref.kind === "channel" ? "#" : "@")
    && !/[\uDC00-\uDFFF]/u.test(text[ref.end] ?? "")
    && /^[0-9a-f]{64}$/u.test(ref.id) && !/^0+$/u.test(ref.id)
    && encoder.encode(text.slice(ref.start, ref.end)).length <= max;
}

function needsLookup(text: string, references: readonly SpaceReference[]): boolean {
  const covered = new Set<number>();
  let end = 0;
  for (const ref of references) {
    if (ref.start < end || !fits(text, ref)) return true;
    end = ref.end;
    if (ref.kind === "channel" && !WORD_CHARACTER.test(text[end] ?? "")) covered.add(ref.start);
  }
  for (let at = text.indexOf("#"); at >= 0; at = text.indexOf("#", at + 1)) {
    if (!covered.has(at) && at + 1 < text.length && !/\s/u.test(text[at + 1]!)) return true;
  }
  return false;
}

/** Channel names may start with punctuation or emoji and may contain spaces. */
export function withPrivateChannelSpans(
  text: string,
  references: readonly SpaceReference[],
  channels: readonly ChannelFacts[],
): SpaceReference[] {
  const byName = new Map<string, ChannelFacts>();
  for (const channel of channels) {
    if (channel.isPrivate && channel.name && !byName.has(channel.name)) byName.set(channel.name, channel);
  }
  // At most 100 distinct lengths (ROOM_CHANNEL_NAME_BYTES).
  const lengths = [...new Set([...byName.keys()].map(name => name.length))].sort((a, b) => b - a);
  const matches: SpaceReference[] = [];
  const recovered = new Map<string, number>();
  for (let at = text.indexOf("#"); at >= 0; at = text.indexOf("#", at + 1)) {
    for (const length of lengths) {
      const end = at + 1 + length;
      if (end > text.length || WORD_CHARACTER.test(text[end] ?? "")) continue;
      const channel = byName.get(text.slice(at + 1, end));
      if (!channel) continue;
      const id = channel.channelId;
      matches.push({ start: at, end, kind: "channel", id });
      recovered.set(id, (recovered.get(id) ?? 0) + 1);
      at = end - 1;
      break;
    }
  }

  const result: SpaceReference[] = [];
  let next = 0;
  const append = (ref: SpaceReference) => {
    if ((result.at(-1)?.end ?? 0) > ref.start) throw new SendIntentError("invalid_send_request");
    result.push(ref);
  };
  for (const ref of [...references].sort((a, b) => a.start - b.start)) {
    if (!fits(text, ref)) {
      if (ref.kind === "channel" && recovered.get(ref.id) === 1) continue;
      throw new SendIntentError("invalid_send_request");
    }
    while (next < matches.length && matches[next]!.end <= ref.start) append(matches[next++]!);
    const match = matches[next];
    if (match && match.start < ref.end) {
      // A longer private name wins over an obsolete partial span. A
      // conflicting overlap cannot safely be represented on the wire.
      if (match.start !== ref.start || ref.end > match.end) throw new SendIntentError("invalid_send_request");
      continue;
    }
    append(ref);
  }
  while (next < matches.length) append(matches[next++]!);
  return result;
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
  if (!needsLookup(text, references)) return [...references];
  let channels = source.known(spaceId);
  if (channels === null) {
    await source.load(spaceId).catch(() => undefined);
    channels = source.known(spaceId);
  }
  if (channels === null) throw CHANNELS_UNKNOWN;
  return withPrivateChannelSpans(text, references, channels);
}

/** A generated text file cannot rely on native message authoring to mask names. */
export async function redactedFileText(
  spaceId: string,
  text: string,
  picks: readonly SpaceReference[],
  source: ChannelSource,
): Promise<string> {
  if (!text.includes("#")) return text;
  const spans = await redactReferences(spaceId, text, [], source);
  const publicIds = new Set(source.known(spaceId)?.filter(channel => !channel.isPrivate).map(channel => channel.channelId));
  const hidden = [...spans, ...picks.filter(ref => ref.kind === "channel" && !publicIds.has(ref.id))]
    .sort((a, b) => a.start - b.start);
  const parts = [];
  let end = 0;
  for (const ref of hidden) {
    if (ref.start >= end) parts.push(text.slice(end, ref.start), "#…");
    end = Math.max(end, ref.end);
  }
  return parts.join("") + text.slice(end);
}
