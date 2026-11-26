import { commandErrorMessage } from "../../commandErrors";
/**
 * How a message's text shows (test round 1, wave 4): the markup, links, mentions, Space invitation
 * cards, link embeds and the line a reply quotes, and the Settings > Privacy group that governs
 * links and previews.
 */
export const messageBodyMessages = {
  unknownChannelChip: "#unknown-channel",
  unknownChannelLabel: "A channel you can't see",
  markup: {
    spoilerHidden: "Spoiler, hidden. Press to reveal.",
    codeLabel: (language: string | null) => (language === null ? "Code" : `Code, ${language}`),
    copyCode: "Copy code",
    codeCopied: "Copied",
    codeCopyFailed: "The code couldn't be copied.",
  },

  // The question a link asks before it opens.
  link: {
    confirmTitle: "Open this link?",
    confirmDescription: "Opens in your browser. Only open links you trust.",
    confirmLabel: "Open link",
    openFailed: "The link couldn't be opened.",
    asciiForm: (host: string) =>
      `The name uses letters that can look like others. Browsers see it as ${host}.`,
    credentials:
      "The real site is the bold part after the “@”.",
    trustLabel: (host: string) => `Trust ${host}`,
    trustDescription:
      "Links to this site open without asking. Undo in Settings > Privacy.",
  },

  // A Space invitation link inside the text (the card under it says the rest).
  spaceLink: {
    label: "Space invitation link",
  },

  // The card under a message that holds a Space invitation link.
  invite: {
    title: "Space invitation",
    kind: (kind: "invite" | "join") => (kind === "invite" ? "Personal invite link" : "Space join link"),
    waiting: "Looking up this invitation…",
    members: (count: number) => (count === 1 ? "1 member" : `${count} members`),
    online: (count: number) => `${count} online`,
    invitedBy: (name: string, kind: "invite" | "join") =>
      kind === "invite" ? `Invited by ${name}` : `Shared by ${name}`,
    needsApproval: "Joining needs approval",
    expires: (when: string) => `Expires ${when}`,
    join: "Join",
    open: "Open",
    retry: "Try again",
    loadPreview: "Load preview",
    loadHint: "Private link. Load its preview.",
    joinLabel: (name: string) => `Join ${name}`,
    openLabel: (name: string) => `Open ${name}`,
    member: "You're a member",
    states: {
      expired: "Expired",
      revoked: "Revoked",
      notForYou: "Not for you",
      invalid: "Invalid",
      unreachable: "Unreachable",
      needsUpdate: "Needs an update",
    },
    details: {
      expired: "This invitation has run out.",
      revoked: "It was taken back.",
      notForYou: "It was made for someone else.",
      invalid: "This isn't a working invitation link.",
      unreachable: "Nobody could be reached to check it.",
      needsUpdate: "The device that shared it needs to update Yappers for this.",
    },
  },

  // Embeds under a message: images, YouTube videos and video links.
  embed: {
    openImage: (name: string) => `Open image ${name}`,
    loadImage: "Load image",
    loadPreview: "Load preview",
    loadingImage: "Loading image…",
    failures: {
      unavailable: "The image couldn't be loaded.",
      tooLarge: "The image is too large to preview.",
      failed: "The image couldn't be shown.",
    },
    retry: "Try again",
    playVideo: "Play video",
    playAudio: "Play audio",
    loadPlayer: "Load Spotify player",
    providerTitle: (provider: string) => `${provider} player`,
    providerPlayer: (provider: string) => `${provider} player`,
    loadingMedia: "Loading media…",
    mediaTooLarge: "Too large to play here. Open it in your browser.",
    mediaUnsupported: "This media can't play here. Open it in your browser.",
    mediaUnavailable: "The media couldn't be loaded. Try again or open it in your browser.",
    twitchUnsupported: "Twitch can't play here. Open it in your browser.",
    spotifyManualPlay: "Spotify requires Play inside its player after loading.",
    stopVideo: "Stop",
    openInBrowser: "Open in browser",
    openLink: (title: string) => `Open ${title}`,
  },

  // The line above a reply.
  reply: {
    deleted: "Original message was deleted",
    missing: "Original message unavailable",
    attachment: "Attachment",
    noText: "Message",
    quoteLabel: (author: string, excerpt: string) =>
      `Reply to ${author}: ${excerpt}. Go to the message.`,
    jumpFurther: "That message is further back.",
    keepLoading: "Keep loading",
    jumpMissing: "That message is no longer here.",
    jumpFailed: "That message couldn't be opened.",
    retry: "Try again",
  },

  // Settings > Privacy: link previews and the sites whose links open without asking.
  settings: {
    groupTitle: "Link previews",
    groupDescription: "What links can load before you press them.",
    previews: "Load link previews",
    previewsDescription:
      "Shows images, titles and invite details. Sites can see your IP.",
    previewsPrivate:
      "Link previews are off in Private mode. Switch to Standard to load them.",
    previewsUnavailable: "Link preview settings couldn't be read.",
    previewsSaveFailed: (code: string): string => commandErrorMessage("en", code),
    trustedTitle: "Trusted sites",
    trustedDescription: "Links to these sites open without asking.",
    trustedEmpty: "No trusted sites yet. Choose “Trust” when a link asks to open.",
    untrust: (host: string) => `Stop trusting ${host}`,
    untrustConfirmTitle: (host: string) => `Stop trusting ${host}?`,
    untrustConfirmDescription: "Links to this site will ask before opening on this device.",
    untrustConfirmAction: "Stop trusting",
  },
} as const;
