// The send boundary's privacy net (#220, G0). Every channel text message -- sent at Enter, retried,
// or put back after a restart -- reaches `scoped_send_message` through `sendScoped`, and the native
// author rewrites a private channel's name to "#…" only where a reference spans it
// (`hub-app`'s `author_text_refs`). A span the composer lost on the way would let the name go out in
// clear text, so here, at that one boundary, every "#name" of a private channel this reader sees that
// no reference covers gets one. Picked spans stay as they are. Pure.

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { SpaceReference } from "../../state/sendIntents";

const WORD_CHARACTER = /[\p{L}\p{N}_-]/u;
/** A "#" after these is inside an address or path, not a mention (`channelModel.ts`). */
const NOT_BEFORE = /[\p{L}\p{N}_./:-]/u;

/** `references` and a channel reference for every uncovered "#name" of a private text channel, ascending. */
export function withPrivateChannelSpans(
  text: string,
  references: readonly SpaceReference[],
  channels: readonly Pick<ScopedChannelSummary, "channelId" | "name" | "channelType" | "isPrivate">[],
): SpaceReference[] {
  const named = channels
    .filter((channel) => channel.isPrivate && channel.name.length > 0)
    .sort((left, right) => right.name.length - left.name.length);
  const all = [...references];
  if (named.length === 0 || !text.includes("#")) return all;
  const covered = (at: number) => references.some((reference) => reference.start <= at && at < reference.end);
  for (let at = text.indexOf("#"); at >= 0; at = text.indexOf("#", at + 1)) {
    if (covered(at) || (at > 0 && NOT_BEFORE.test(text[at - 1] ?? ""))) continue;
    const channel = named.find((candidate) => {
      const end = at + 1 + candidate.name.length;
      return text.startsWith(candidate.name, at + 1) && !WORD_CHARACTER.test(text[end] ?? "")
        && !references.some((reference) => reference.start < end && at < reference.end);
    });
    if (channel === undefined) continue;
    const end = at + 1 + channel.name.length;
    all.push({ start: at, end, kind: "channel", id: channel.channelId });
    at = end - 1;
  }
  return all.sort((left, right) => left.start - right.start);
}
