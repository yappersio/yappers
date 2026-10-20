// A Space channel's shared content for the preview (test round 1, T23): `scoped_shared_content`
// lists the media, files and links of a text channel, newest first, from the messages the channel
// already holds (`scoped-messages.mjs`), so an attachment fetched or a message sent shows here at
// once. A query reads at most `SCAN_CAP` messages and answers the cursor to go on from, as the
// backend's does (`crates/hub-app/src/shared_content.rs`); the channel's access gate applies.

import { hexCursor, parseHexCursor } from "./ids.mjs";
import { refuse } from "./scoped-context.mjs";
import { channelModeFor } from "./scoped-state.mjs";

const MAX_PAGE_LIMIT = 100;
const SCAN_CAP = 60;
const LINK = /https?:\/\/[^\s<>"`]+/giu;

/** The entries of one message that belong to `kind`. */
function entriesOf(message, kind) {
  if (message.content.kind !== "available") return [];
  const head = {
    createOperationId: message.createOperationId,
    authorAccountId: message.authorAccountId,
    authorDisplayName: null,
    originAccountId: kind === "links" ? null : message.authorAccountId,
    createdAtMs: message.createdAtMs,
  };
  if (kind === "links") {
    const links = [
      ...new Set(((message.content.text ?? "").match(LINK) ?? []).map((url) => url.replace(/[.,;:!?)]+$/u, ""))),
    ];
    return links.map((url) => ({ ...head, item: { kind: "link", url } }));
  }
  return message.content.attachments
    .filter((attachment) => {
      const media = attachment.mediaType.startsWith("image/") || attachment.mediaType.startsWith("video/");
      return media === (kind === "media");
    })
    .map((attachment) => ({ ...head, item: { kind: "attachment", attachment } }));
}

export function sharedContentHandlers(context) {
  return {
    remove_download(args) {
      const channel = context.channel(context.memberSpace(args.spaceId), args.channelId);
      const message = channel.messages.find((entry) => entry.createOperationId === args.createOperationId);
      const file = message?.content.attachments?.find((entry) => entry.originOperationId === args.originOperationId);
      if (!file) refuse("download_changed");
      if (message.authorAccountId === context.localAccountId()) refuse("download_sent_by_you");
      if (file.fileName !== args.expected.fileName || file.plaintextBytes !== args.expected.plaintextBytes) refuse("download_changed");
      file.state = "not_downloaded";
      context.invalidate({ kind: "spaceChannel", spaceId: args.spaceId, channelId: args.channelId });
      return null;
    },
    scoped_shared_content(args) {
      const space = context.memberSpace(args.spaceId);
      const channel = context.channel(space, args.channelId);
      if (channelModeFor(space, channel, context.localAccountId()) === null) refuse("scoped_no_channel_access");
      if (channel.channelType !== "text") refuse("scoped_rejected");
      if (!["media", "files", "links"].includes(args.kind)) refuse("scoped_invalid_input");
      if (!Number.isInteger(args.limit) || args.limit < 1 || args.limit > MAX_PAGE_LIMIT) {
        refuse("scoped_invalid_input");
      }
      let index = channel.messages.length;
      if (args.before !== null && args.before !== undefined) {
        const offset = parseHexCursor(args.before);
        if (offset === null || offset > index) refuse("scoped_invalid_input");
        index = offset;
      }
      const entries = [];
      let scanned = 0;
      while (index > 0) {
        index -= 1;
        scanned += 1;
        entries.push(...entriesOf(channel.messages[index], args.kind));
        if (entries.length >= args.limit || scanned >= SCAN_CAP) break;
      }
      return { entries, nextCursor: index > 0 ? hexCursor(index) : null };
    },
  };
}
