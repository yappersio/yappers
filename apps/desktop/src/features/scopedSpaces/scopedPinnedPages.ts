// The pinned panel's list over its pages: every pin shows, a page of the newest first and the older
// ones as the reader asks for more. A message pinned again between two reads moves to the front
// of the next first page; one already listed is not listed twice.

export interface PinnedPage<T extends { messageId: string }> {
  messages: readonly T[];
  nextCursor: string | null;
}

/** `list` with `page`'s older pins after it, each message once, and `page`'s cursor. */
export function appendPinnedPage<T extends { messageId: string }>(
  list: PinnedPage<T>,
  page: PinnedPage<T>,
): PinnedPage<T> {
  const listed = new Set(list.messages.map((message) => message.messageId));
  return {
    messages: [...list.messages, ...page.messages.filter((message) => !listed.has(message.messageId))],
    nextCursor: page.nextCursor,
  };
}

/** What the panel shows besides the pins listed so far. */
export interface PinnedListView {
  /** Show more: an older page is left. */
  more: boolean;
  /** The empty state: no pin listed and no older page left. */
  empty: boolean;
}

/**
 * `list`'s view: More whenever its cursor names an older page, an empty page included (a page's
 * pins can all be held from this reader, review R6-I-07), and the empty state only once none is left.
 */
export function pinnedListView<T extends { messageId: string }>(list: PinnedPage<T>): PinnedListView {
  const more = list.nextCursor !== null;
  return { more, empty: list.messages.length === 0 && !more };
}
