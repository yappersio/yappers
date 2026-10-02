// Catalog of Spaces management (design-system 10.4 to 10.7): members, roles,
// moderation, invites, Space and channel settings. New and moved keys only;
// the old ones stay in scopedSpaces until P3-z. Owned by P4.

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const spaceAdminMessages = {
  moderationLog: {
    title: "Moderation log",
    description: "Records available on this device. Pages show separate selections, so newer records may appear later. Names are current; times come from authors.",
    refresh: "Refresh",
    loading: "Reading local records…",
    unavailable: "Moderation history is not available with your current access.",
    failed: "Couldn’t read moderation history.",
    emptyPage: "No visible records on this page.",
    partial: "Only part of the history is shown. More records may exist, or this device may lack the evidence or access needed to show them.",
    next: "Next records",
    captured: "Read on this device",
    authorTime: "Author-reported time",
    account: "Account",
    targetAccount: "Target account",
    channel: "Channel",
    targetRecord: "Target record ID",
    role: "Role",
    record: "Record ID",
    statuses: {
      effective: "Effective",
      without_effect: "Without effect",
      held: "Held"
    },
    reasons: {
      rules_without_effect: "The current rules give this record no effect.",
      awaiting_evidence: "Held while required evidence is unavailable.",
      invalid_target: "The target does not satisfy this action’s rules."
    },
    actions: {
      message_deleted: "Message deletion",
      member_kicked: "Member kick",
      member_banned: "Member ban",
      member_unbanned: "Member unban",
      space_updated: "Space settings change",
      space_archived: "Space archive change",
      channel_created: "Channel creation",
      channel_updated: "Channel settings change",
      channel_archived: "Channel archive change",
      channel_access_changed: "Channel access change",
      category_created: "Category creation",
      category_updated: "Category change",
      category_archived: "Category archive change",
      role_created: "Role creation",
      role_updated: "Role change",
      role_deleted: "Role deletion",
      role_assigned: "Role assignment",
      role_unassigned: "Role removal",
      admin_appointed: "Admin appointment",
      admin_removed: "Admin removal",
      ownership_transferred: "Ownership transfer",
      word_filter_changed: "Word filter change"
    },
    count: (count: number) => `${count} records on this page`,
  },
  // Members panel: titles and counts, in each concept's words.
  membersTitle: "Members",
  hereNowTitle: "Here now",
  peersTitle: "Peers",
  spaceKicker: "Space",
  membersCount: (total: number) => (total === 1 ? "1 member" : `${total} members`),
  totalCount: (total: number) => `${total} total`,
  onlineOf: (online: number, total: number) => `${online} of ${total}`,
  onlineAndTotal: (online: number, total: number) => `${online} online · ${total} total`,
  ofTotalOnline: (total: number) => `of ${total} online`,
  onlineCaps: "Online",
  membersCaps: "Members",
  sections: {
    all: "Members",
    online: "Online",
    hereNow: "Here now",
    away: "Away",
    offline: "Offline",
    direct: "Direct",
    relayed: "Via relay",
    reachable: "Online",
  },
  // Rows: what presence proved, and this device's path.
  you: "You",
  youSuffix: "(you)",
  youTag: "You",
  thisDevice: "This device",
  thisDeviceHidden: "This device · status hidden",
  online: "Online",
  offline: "Offline",
  lastSeen: (ago: string) => `Last seen ${ago}`,
  lastSeenNow: "Last seen just now",
  pathDirect: "direct",
  pathRelayed: "via relay",
  linkDirect: "Direct",
  linkRelay: "Relay",
  rtt: (ms: number) => `${ms} ms`,
  // Finding a member (Aperture).
  findMember: "Find a member",
  findClose: "Stop finding",
  findClear: "Clear",
  findPlaceholder: "Name",
  findNone: "No member has that name.",
  onlyYou: "Only you are here. Invite people from the Space menu.",
  moderationUnavailable: "Member actions are unavailable",
  // Feet.
  offlineCount: (count: number) => `${count} offline`,
  offlineReach: "Messages reach them when they're back",
  showAll: (total: number) => `Show all ${total} members`,
  showHereNow: "Show who's here",
  endToEnd: "End-to-end encrypted",
  spaceIdLabel: "Space ID",
  linkedPeers: (count: number) =>
    count === 0 ? "No live links right now" : count === 1 ? "Linked with 1 peer" : `Linked with ${count} peers`,
  directCount: (count: number) => `${count} direct`,
  relayedCount: (count: number) => (count === 1 ? "1 through a relay" : `${count} through a relay`),
  shelfNote: (direct: number, relayed: number) =>
    direct + relayed === 0
      ? "Messages live on members' devices, end-to-end encrypted, and sync when you meet."
      : `${direct} direct, ${relayed} through a relay. Messages live on members' devices, end-to-end encrypted.`,
  relayBrand: "Relay",
  waitingForPeers: "Waiting for peers.",
  waitingForPeersDetail: (space: string) =>
    `Nobody from ${space} is reachable right now. Everything you write is kept on this device and syncs when someone comes online.`,
  // Moderation.
  banTypePrompt: (name: string) => `Type ${name} to ban them.`,
  // The invite dialog's share section under Invite only (`ScopedJoinPolicyControls`).
  inviteSwitchToLinkDetail:
    "To share a code or link, let anyone who has one join: they join right away, without approval. You can change this back in Space settings.",
  inviteSwitchToLink: "Open to anyone with a code",
  inviteSwitchingToLink: "Allowing links…",
  inviteLinkNeedsManager: "Someone who manages this Space can allow joining by code or link.",
  // Space settings.
  sectionTitles: {
    space: "Space",
    categories: "Categories",
    joining: "Joining",
    requests: "Join requests",
    history: "History",
    roles: "Roles",
    moderation: "Moderation",
    members: "Members",
  },
  // Space settings > Members: who owns the Space, and the owner's transfer.
  ownerLabel: "Owner",
  membersLoading: "Loading members…",
  transferLabel: "New owner",
  transferPlaceholder: "Pick a member",
  transferShowAll: "Show all",
  transferHint: "You confirm twice before anything changes.",
  transferPickRequired: "Choose a member from the list.",
  transferNobody: "There is nobody else in this Space to hand it to.",
  backdropLabel: "Backdrop",
  backdropHint: "Only on this device.",
  removeAvatarTitle: "Remove the Space avatar?",
  removeAvatarDetail: "Everyone sees the Space's generated art instead.",
  categoriesCount: (count: number) => (count === 1 ? "1 category" : `${count} categories`),
  renameCategoryTitle: "Rename category",
  renameCategoryAction: (name: string) => `Rename ${name}`,
  archiveCategoryAction: (name: string) => `Archive ${name}`,
  archiveCategoryTitle: (name: string) => `Archive category ${name}?`,
  archiveCategoryDetail: "The category goes away for everyone in this Space. Its channels and their messages stay.",
  joinPolicyDescription: (policy: ScopedJoinPolicy) => {
    switch (policy) {
      case "invite_only":
        return "Only people you invite by name can join.";
      case "approval":
        return "Anyone with the join link can ask; you approve each request.";
      case "open":
        return "Anyone with the join link joins right away.";
    }
  },
  joinLinkLabel: "Join link",
  // Channel settings.
  granteeKinds: { everyone: "everyone", role: "role", member: "member" },
  granteeShowAll: "Show all",
} as const;
