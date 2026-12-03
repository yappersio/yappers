/**
 * Forwarding and the file menus: Forward on a message, the picker of chats it goes to, the
 * "Forwarded" label a forwarded message wears, and the actions a file's menu adds (copy the
 * picture, save, open with another app, keep a sticker).
 */
export const forwardMessages = {
  // The label over a forwarded message.
  forwarded: "Forwarded",

  // Menu items.
  forward: "Forward",
  forwardFile: "Forward file",
  copyImage: "Copy image",
  imageCopied: "Image copied",
  copyImageFailed: "Couldn't copy the image.",
  saveAs: "Save as…",
  fileActions: "File",

  // The picker.
  title: "Forward to",
  search: "Search chats",
  clearSearch: "Clear search",
  resultCount: (count: number): string => (count === 1 ? "1 chat" : `${count} chats`),
  noMatch: (query: string): string => (query === "" ? "No chats to forward to yet." : `No chat matches "${query}".`),
  loading: "Loading chats…",
  listLabel: "Chats to forward to",
  people: "People",
  groups: "Groups",
  channel: (channel: string, space: string): string => `#${channel} · ${space}`,
  chosen: (count: number, limit: number): string => `${count} of ${limit} chosen`,
  limitReached: (limit: number): string => `You can forward to ${limit} chats at once.`,
  send: "Forward",
  sendTo: (count: number): string => (count === 1 ? "Forward to 1 chat" : `Forward to ${count} chats`),
  cancel: "Cancel",
  sending: "Forwarding…",

  // How it went.
  sent: (count: number): string => (count === 1 ? "Forwarded to 1 chat" : `Forwarded to ${count} chats`),
  partlyFailed: (failed: number, total: number): string => `Couldn't forward to ${failed} of ${total} chats.`,
  failed: "Couldn't forward the message.",

  // Files this device does not hold yet.
  downloadFirstTitle: "Download the files first?",
  downloadFirstDetail: (count: number): string =>
    count === 1
      ? "One file of this message isn't on this device yet. A forward sends your own copy, so it downloads first."
      : `${count} files of this message aren't on this device yet. A forward sends your own copies, so they download first.`,
  downloadFirstConfirm: "Download",
  downloadFailed: "A file couldn't be downloaded, so nothing was forwarded.",
};
