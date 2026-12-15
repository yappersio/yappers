// The native author only rewrites usable channel spans. Keep picked IDs
// across renames, and resolve every other #name before it can leave.
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { SendIntentError, type SpaceReference } from "../../state/sendIntents";

type ChannelFacts = Pick<ScopedChannelSummary, "channelId" | "name" | "channelType" | "isPrivate">;
const WORD_CHARACTER = /[\p{L}\p{M}\p{N}_-]/u;
const encoder = new TextEncoder();

// Fold for comparison only. Split before each non-word character so every
// legal end of a channel name is a token boundary, even in "#staff room".
const NAME_BOUNDARY = new RegExp(`(?!${WORD_CHARACTER.source})`, "u");
function nameKey(name: string): string {
  return name.normalize("NFD").toLowerCase().toUpperCase().normalize("NFD");
}

interface NameNode {
  next: Map<string, NameNode>;
  fail?: NameNode;
  match?: { channel: ChannelFacts; length: number };
}

// Reverse Aho-Corasick: the best match at each # is known in one pass,
// even when names contain more hashes. Prefer the longest private match.
function channelMatches(text: string, channels: readonly ChannelFacts[], requireKnown: boolean) {
  const root: NameNode = { next: new Map() };
  for (const channel of channels) {
    if (!channel.name || (!channel.isPrivate && !requireKnown)) continue;
    const tokens = `#${channel.name}`.split(NAME_BOUNDARY);
    let node = root;
    for (const token of tokens.reverse()) {
      const key = nameKey(token);
      let child = node.next.get(key);
      if (!child) {
        child = { next: new Map() };
        node.next.set(key, child);
      }
      node = child;
    }
    if (!node.match?.channel.isPrivate) node.match = { channel, length: tokens.length };
  }
  function advance(node: NameNode, key: string): NameNode {
    while (node.fail && !node.next.has(key)) node = node.fail;
    return node.next.get(key) ?? root;
  }
  const queue = [root];
  for (const node of queue) {
    for (const [key, child] of node.next) {
      child.fail = node.fail ? advance(node.fail, key) : root;
      if (!child.match?.channel.isPrivate && child.fail.match) child.match = child.fail.match;
      queue.push(child);
    }
  }

  const matches = new Map<number, { channel: ChannelFacts; end: number }>();
  if (!root.next.size) return matches;
  const tokens = text.split(NAME_BOUNDARY);
  const offsets = new Uint32Array(tokens.length + 1);
  offsets[tokens.length] = text.length;
  let node = root;
  for (let i = tokens.length - 1; i >= 0; i--) {
    const token = tokens[i]!;
    offsets[i] = offsets[i + 1]! - token.length;
    node = advance(node, nameKey(token));
    if (node.match) {
      const { channel, length } = node.match;
      matches.set(offsets[i]!, { channel, end: offsets[i + length]! });
    }
  }
  return matches;
}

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

function needsLookup(text: string, references: readonly SpaceReference[], covered = new Set<number>()): boolean {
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
  requireKnown = false,
): SpaceReference[] {
  const names = channelMatches(text, channels, requireKnown);
  const publicNames = new Set<number>();
  const matches: SpaceReference[] = [];
  const recovered = new Map<string, number>();
  for (let at = text.indexOf("#"); at >= 0; at = text.indexOf("#", at + 1)) {
    const found = names.get(at);
    if (!found) continue;
    const { channel, end } = found;
    if (!channel.isPrivate) {
      publicNames.add(at);
      continue;
    }
    const id = channel.channelId;
    const match: SpaceReference = { start: at, end, kind: "channel", id };
    if (!fits(text, match)) throw new SendIntentError("invalid_send_request");
    matches.push(match);
    recovered.set(id, (recovered.get(id) ?? 0) + 1);
    at = end - 1;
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
      // At the same hash prefer the whole name, including a pick such
      // as "#staff room" that contains the private prefix "#staff".
      if (match.start !== ref.start) throw new SendIntentError("invalid_send_request");
      if (ref.end <= match.end) continue;
      next++;
    }
    append(ref);
  }
  while (next < matches.length) append(matches[next++]!);
  if (requireKnown && needsLookup(text, result, publicNames)) throw { code: "scoped_channel_unverified" };
  return result;
}

export interface ChannelSource {
  /** The Space's channels as last read, or null while they are not known. */
  known(spaceId: string): readonly ChannelFacts[] | null;
  /** Reads them now. Rejects if only the old cache is available. */
  load(spaceId: string): Promise<void>;
}

/** A temporary lookup failure can still leave usable private spans to save. */
export class ChannelsUnknown {
  readonly code = "scoped_busy";
  constructor(readonly references: SpaceReference[]) {}
}

/** A cache hit can protect a name across a rename. A miss or public
 * spelling needs a fresh read before it can be trusted. */
export async function redactReferences(
  spaceId: string,
  text: string,
  references: readonly SpaceReference[],
  source: ChannelSource,
  requireKnown = false,
): Promise<SpaceReference[]> {
  if (!needsLookup(text, references)) return [...references];
  const cached = source.known(spaceId);
  const saved = cached ? withPrivateChannelSpans(text, references, cached) : [...references];
  if (cached && !needsLookup(text, saved)) return saved;
  const channels = await source.load(spaceId).then(() => source.known(spaceId), () => null);
  if (channels === null) throw new ChannelsUnknown(saved);
  return withPrivateChannelSpans(text, saved, channels, requireKnown);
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
