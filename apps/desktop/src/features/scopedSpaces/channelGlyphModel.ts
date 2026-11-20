// Which sign a text channel's row in the channel list wears (design-system 10.2, test round 1,
// T19): the icon its owner chose, else the app mark for an app room (webxdc S6r2), a lock for a
// private channel, a megaphone for one the reader only reads, or the hash. Pure: the row draws
// what this says.

export type ChannelRowGlyph = "icon" | "app" | "lock" | "megaphone" | "hash";

export interface ChannelRowSign {
  /** The sign at the start of the row's name. */
  glyph: ChannelRowGlyph;
  /** Whether a private channel's lock stands at the row's end instead of before the name. */
  trailingLock: boolean;
}

/**
 * The sign of a text channel's row. `ownIcon` is a channel whose chosen icon the library has: it
 * takes the place before the name, so a private channel's lock moves to the end, as Horizon draws it
 * for every private channel (`lockAtEnd`, whose concept keeps the hash there). A channel whose icon
 * the library lacks is drawn as any other (`ownIcon` false).
 */
export function channelRowSign(
  channel: { isPrivate: boolean; readOnly: boolean; app?: boolean },
  options: { ownIcon: boolean; lockAtEnd: boolean },
): ChannelRowSign {
  // An app room keeps its mark before the name, as a channel with its own icon does.
  const leadingMark = options.ownIcon || channel.app === true;
  const trailingLock = channel.isPrivate && (options.lockAtEnd || leadingMark);
  if (options.ownIcon) return { glyph: "icon", trailingLock };
  if (channel.app === true) return { glyph: "app", trailingLock };
  if (channel.isPrivate && !trailingLock) return { glyph: "lock", trailingLock };
  return { glyph: channel.readOnly ? "megaphone" : "hash", trailingLock };
}
