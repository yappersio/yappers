// Catalog of Spaces management (design-system 10.4 to 10.7): members, roles,
// moderation, invites, Space and channel settings. New and moved keys only;
// the old ones stay in scopedSpaces until P3-z. Owned by P4.

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const spaceAdminMessages = {
  moderationLog: {
    title: "Moderation log",
    description: "Moderation actions seen on this device.",
    refresh: "Refresh",
    loading: "Reading local records…",
    unavailable: "You can't see moderation history.",
    failed: "Couldn’t read moderation history.",
    emptyPage: "No visible records on this page.",
    partial: "Only part of the history is shown. More may exist.",
    stale: "New records may have arrived. Refresh to start over.",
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
      awaiting_evidence: "Held until missing details arrive.",
      invalid_target: "The target does not satisfy this action’s rules."
    },
    void: "Undo",
    voidTitle: "Undo this change?",
    voidDetail: "Everything this change took comes back for every member, as if it never happened.",
    voidConfirm: "Undo change",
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
      word_filter_changed: "Word filter change",
      member_purged: "Member messages deletion",
      content_pruned: "Old messages deletion",
      slow_mode_set: "Slow mode change",
      new_member_wait_set: "New member wait change",
      sound_added: "Sound added",
      sound_updated: "Sound change",
      sound_removed: "Sound removal",
      permissions_changed: "Permission change",
      loss_voided: "Change undone by the owner",
      member_timed_out: "Member timeout",
      member_timeout_lifted: "Member timeout lifted",
      space_locked_down: "Lockdown change",
      join_guard_set: "Join limit change"
    },
    timedOutUntil: (until: string) => `Timeout until ${until}`,
    joinGuardLine: (joins: number, minutes: number) =>
      joins === 0 ? "Join limit off" : `At most ${joins} joins per ${minutes} minutes`,
    count: (count: number) => `${count} records on this page`,
  },
  // Members panel: titles and counts, in each concept's words.
  membersTitle: "Members",
  hereNowTitle: "Here now",
  peersTitle: "Connections",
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
  ownStatusHidden: "Status hidden",
  online: "Online",
  offline: "Offline",
  lastSeen: (ago: string) => `Last seen ${ago}`,
  lastSeenNow: "Last seen just now",
  lastSeenNowShort: "now",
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
  showAll: (total: number) => (total === 1 ? "Show the 1 member" : `Show all ${total} members`),
  showHereNow: "Show who's here",
  botsCount: (count: number) => (count === 1 ? "1 bot" : `${count} bots`),
  membersBreakdown: (total: number, people: number, bots: number) =>
    `${total === 1 ? "1 member" : `${total} members`} (${people === 1 ? "1 person" : `${people} people`} · ${bots === 1 ? "1 bot" : `${bots} bots`})`,
  spaceIdLabel: "Space ID",
  linkedPeers: (count: number) =>
    count === 0 ? "No live links right now" : count === 1 ? "Connected to 1 person" : `Connected to ${count} people`,
  directCount: (count: number) => `${count} direct`,
  relayedCount: (count: number) => (count === 1 ? "1 through a relay" : `${count} through a relay`),
  shelfNote: (direct: number, relayed: number) =>
    `${direct} direct, ${relayed} through a relay.`,
  waitingForPeers: "Waiting for members.",
  waitingForPeersDetail: (space: string) =>
    space.length > 0 ? `Nobody from ${space} is reachable right now.` : "No one is reachable right now.",
  // Moderation.
  banTypePrompt: (name: string) => `Type ${name} to ban them.`,
  // Space settings.
  sectionTitles: {
    space: "Space",
    categories: "Categories",
    joining: "Joining",
    requests: "Join requests",
    history: "History",
    expressions: "Expressions",
    roles: "Roles",
    moderation: "Moderation",
    safety: "Safety",
    members: "Members",
    sounds: "Sounds",
  },
  // Space settings > Members: who owns the Space, and the owner's transfer.
  ownerLabel: "Owner",
  membersLoading: "Loading members…",
  transferLabel: "New owner",
  transferHint: "You confirm twice before anything changes.",
  transferPickRequired: "Choose a member from the list.",
  offerNobody: "There is nobody else in this Space to offer it to.",
  backdropLabel: "Backdrop",
  backdropHint: "Only on this device.",
  removeAvatarTitle: "Remove the Space avatar?",
  removeAvatarDetail: "Everyone sees the Space's generated art instead.",
  categoriesCount: (count: number) => (count === 1 ? "1 category" : `${count} categories`),
  renameCategoryTitle: "Category name",
  renameCategoryAction: (name: string) => `Rename ${name}`,
  archiveCategoryAction: (name: string) => `Archive ${name}`,
  archiveCategoryTitle: (name: string) => `Archive category ${name}?`,
  archiveCategoryDetail: "The category goes away for everyone. Its channels and messages stay.",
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
} as const;
