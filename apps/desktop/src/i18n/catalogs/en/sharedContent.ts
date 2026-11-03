/**
 * The shared-content panel (test round 1, T23): the media, files and links of a direct
 * conversation or a Space channel, in a panel from the right of it. `scope` says which of the two
 * the panel sits in.
 */
type Kind = "media" | "files" | "links";
type Scope = "dm" | "channel" | "group";

export const sharedContentMessages = {
  // Opening and closing.
  open: "Shared media, files and links",
  title: "Shared content",
  // Back leaves the panel for the column's own: a DM's profile, a channel's members.
  backToProfile: "Back to profile",
  backToChat: "Back to chat",
  titleGroup: (name: string) => `Shared in ${name}`,
  backToMembers: "Back to members",
  titleDm: (name: string) => `Shared with ${name}`,
  titleChannel: (name: string) => `Shared in #${name}`,

  // Tabs and search.
  tabsLabel: "Kind of shared content",
  media: "Media",
  files: "Files",
  links: "Links",
  searchLabel: (kind: Kind) => (kind === "links" ? "Search links" : "Search file names"),
  searchPlaceholder: (kind: Kind) => (kind === "links" ? "Search links" : "Search names"),
  clearSearch: "Clear search",

  // The lists.
  listLabel: (kind: Kind) =>
    kind === "media" ? "Shared photos and videos" : kind === "files" ? "Shared files" : "Shared links",
  loading: "Loading shared content…",
  errorTitle: "Shared content didn't load",
  retry: "Try again",
  emptyTitle: (kind: Kind) =>
    kind === "media" ? "No photos or videos yet" : kind === "files" ? "No files yet" : "No links yet",
  emptyDetail: (kind: Kind, scope: Scope) => {
    const where = scope === "dm" ? "this conversation" : scope === "group" ? "this group" : "this channel";
    return kind === "media"
      ? `Photos and videos shared in ${where} appear here.`
      : kind === "files"
        ? `Files shared in ${where} appear here.`
        : `Links shared in ${where} appear here.`;
  },
  noMatch: (query: string) => `Nothing matches “${query}” in what has loaded.`,
  newerItems: "Newer items",
  keepLooking: "Keep looking",
  lookingOlder: "Looking through older messages…",
  moreFailed: "The next part didn't load.",
  end: (scope: Scope) =>
    scope === "dm" ? "That's everything in this conversation." : scope === "group" ? "That's everything in this group." : "That's everything in this channel.",

  // A row.
  showInChatFor: (name: string) => `Show ${name} in the chat`,
  openFile: (name: string) => `Open ${name}`,
  downloadFile: (name: string) => `Download ${name}`,
  saveFile: (name: string) => `Save ${name}`,
  openLink: (url: string) => `Open link ${url}`,
  fromYou: "You",
  onDevice: "On this device",
  notOnDevice: "Not downloaded",
  waiting: "Waiting…",

  // Showing a message in the chat.
  jumpMissing: "That message is no longer here.",
  jumpFailed: "That message couldn't be opened. Try again.",
  jumpFurther: "That message is further back.",
  keepLoading: "Keep loading",
  // The conversation, after "Show in chat" opened an older stretch of it.
  viewingOlder: "You're looking at older messages.",
  backToNewest: "Back to the newest",
} as const;
