import { commandErrorMessage } from "../../commandErrors";
// Catalog for the scoped-protocol (ADR 0055) Space surface (plan slices
// S7b2b-d): the Space rail, channel sidebar, channel view, timeline,
// composer and their create dialogs, plus members/invites, join policy and
// requests, the Space avatar, categories/channel ordering, per-channel
// search and message attachments, (plan slice S36a) kick, ban, unban and
// leave, (plan slice S36b) roles and the Admin class, and (plan slice S36c)
// private, read-only and announcement channels and a channel's access
// list. It replaced the
// legacy room-protocol `spaces.ts` catalog at the S7b2e cutover.
//
// `errorMessage` covers every `ScopedErrorCode` (`bridge/scopedValidation.ts`)
// plus a closed set of purely local client-side validation codes no backend
// command ever returns (`scoped_avatar_*`, synthesized by
// `ScopedSpaceAvatarEditor.tsx` before it ever calls the bridge) -- not typed
// against that narrower union so both families share one switch instead of
// two error-rendering paths. S7b2d adds the legacy picker/selection codes
// `pickSpaceAttachments`/`discardSpaceAttachmentSelection`/
// `removeSpaceAttachmentSelectionFile` (reused as-is for the scoped
// composer, see `ScopedComposer.tsx`'s own doc) can return -- every code
// `state/attachment_selections.rs`'s own `map_attachment_selection_error` and
// `pick_space_attachments`'s/`discard_space_attachment_selection`'s/
// `remove_space_attachment_selection_file`'s own direct arms in
// `commands.rs` produce -- plus `space_authority_unavailable`,
// `state_unavailable`, `backend_unavailable` and `device_unlock_failed`,
// each independently reachable from those same calls or from the new
// `scoped_send_attachments`/`scoped_fetch_attachment`/
// `scoped_export_attachment` commands (see `scopedAttachmentsBridge.ts`'s
// own doc for why the latter three also surface the broader legacy codes,
// not only the closed `ScopedErrorCode` set). The device-unlock guard every
// scoped command runs can also return the `platform_vault_*` codes, which
// keep the shared actionable copy from `feedback.ts`.

import type { ScopedPermission } from "../../../bridge/scopedValidation";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";




export const scopedSpacesMessages = {
  relays: {
    title: "Space relay servers",
    priority: "Your own connection settings take priority.",
    change: "Change", view: "View",
    server: (position: number) => `Server ${position}`,
    connected: "Connected",
    connecting: "Connecting",
    unreachable: "Unreachable",
    latency: (milliseconds: number) => `${milliseconds} ms`,
    saved: "Space relay servers updated.",
    none: "No relays set for this Space.",
    invalid: "Enter up to three different HTTPS server addresses without a path.",
    clearTitle: "Clear the Space relays?",
    clearDescription: "Only this Space's server preferences will be cleared.",
    // R7-4: a device-local switch; privacy mode uses a Space's own relays only once it is on.
    trust: "Trust this Space's relay",
    trustHint: "Can make this Space faster. It works without it too.",
    trustChanged: "This Space's relay changed. Trust it again?",
    trustFailed: "Your choice wasn't saved. Try again.",
  },
  railTitle: "Spaces",
  railLoading: "Loading Spaces…",
  railEmptyTitle: "No Spaces yet",
  railEmptyDescription:
    "Create a Space to start chatting with people you invite.",
  railErrorTitle: "Spaces unavailable",
  ownerBadge: "Owner",

  dashboardTitle: "Your Spaces",
  dashboardSort: "Sort Spaces",
  dashboardSortActivity: "Latest activity",
  dashboardSortName: "Name",
  dashboardSortUnread: "Unread first",
  dashboardSortDock: "Dock order",
  dashboardNavSpaces: "Spaces by latest activity",
  dashboardUnreadTitle: "Unread and mentions",
  dashboardVoiceTitle: "Live voice",
  dashboardRecentTitle: "Recent channels",
  dashboardChannelsEmpty: "No text channels available.",
  dashboardNoUnread: "You're up to date.",
  dashboardNoVoice: "No live voice channels.",
  dashboardLoading: "Loading Space activity\u2026",
  dashboardRefreshFailed: "Space activity couldn't be refreshed.",
  directoryOverflowTitle: "Space directory full",
  directoryOverflow: (count: number) =>
    `${count === 1 ? "1 Space is" : `${count} Spaces are`} not listed because the account's Space directory is full. Leave a Space to list ${count === 1 ? "it" : "them"} again.`,
  dashboardUnknown: "Not available yet",
  dashboardOnlineUnknown: "Online count unavailable",
  dashboardNoActivity: "Recent activity unavailable",
  dashboardActivity: (when: string) => `Last activity ${when}`,
  dashboardMembers: (count:number,formatted:string) => `${formatted} ${count===1?"member":"members"}`,
  dashboardOnline: (count: string) => `${count} online`,
  dashboardMentions: (count:number,formatted:string) => `${formatted} ${count===1?"mention":"mentions"}`,
  dashboardMentionsAtLeast: (count:number,formatted:string) => `At least ${formatted} ${count===1?"mention":"mentions"}`,
  dashboardMentionsPartial: "Some mentions may be missing.",
  dashboardChannelInSpace: (channel: string, space: string) => `${channel} in ${space}`,
  dashboardVoicePeople:(count:number,formatted:string)=>`${formatted} ${count===1?"person":"people"}`,
  dashboardVoiceEmpty:"No one here",
  dashboardPeopleMore: (count: string) => `+${count} more`,
  dashboardChannelsMore: (count: string) => `+${count} more ${count === "1" ? "channel" : "channels"}`,
  dashboardVoiceMore: (count: string) => `+${count} more voice ${count === "1" ? "room" : "rooms"}`,

  createSpace: "Create Space",
  createSpaceDialogTitle: "Create a Space",
  spaceNameLabel: "Space name",
  spaceNameRequired: "Enter a Space name.",

  sidebarLoading: "Loading channels…",
  sidebarErrorTitle: "Channels unavailable",
  sidebarEmpty: "Create a text or voice channel to start.",
  uncategorisedChannels: "Channels",
  selectChannelPrompt: "Select a channel to see its messages.",

  createChannel: "Create channel",
  createChannelDialogTitle: "Create a channel",
  channelNameLabel: "Channel name",
  channelNameRequired: "Enter a channel name.",

  create: "Create",
  creating: "Creating…",
  cancel: "Cancel",
  retry: "Retry",

  invalidLinkTitle: "That link isn't valid.",
  invalidLinkDescription:
    "This Space or channel isn't on this device.",
  backToSpaces: "Back to Spaces",

  timelineLoading: "Loading messages…",
  timelineErrorTitle: "Messages unavailable",
  catchingUpLine: "Getting this channel from the Space's members.",
  timelineLabel: (channelName: string) => `Messages in ${channelName}`,
  loadOlder: "Load older messages",
  loadingOlder: "Loading older messages…",
  loadingNewer: "Loading newer messages…",

  editedMarker: "(edited)",
  arrivedAfterRemoval: "arrived after removal",
  // The Space double tick (plan slice M07e2, owner decision 57): never a
  // claim that the message was read.
  messageSent: "Sent",
  messageDelivered: "Delivered",
  deletedMessage: "Message deleted",
  keyPendingMessage: "Waiting to unlock this message…",
  // #168: the (?) on the first message of a run of locked messages.
  keyPendingTipLabel: "About locked messages",
  keyPendingTipNote:
    "Getting this message's key from other members. It can take a few minutes; it opens on its own.",
  contentPendingMessage: "Message content is still downloading…",
  malformedMessage: "This message could not be displayed.",
  emptyMessageContent: "(no content)",

  // Received attachments (S7b2d, brief item 3).
  attachmentSave: "Save…",
  attachmentSaving: "Saving…",
  attachmentSaved: (destination: string) => `Saved to ${destination}`,
  attachmentDownload: "Download",
  attachmentPending: "Waiting…",
  attachmentUnavailable: "Unavailable",
  attachmentWaitingHolder: "Waiting for someone who has this file to come online",
  attachmentPaused: (received: string, total: string) => `Paused, ${received} of ${total}`,
  attachmentRetrying: (received: string, total: string) => `Retrying, ${received} of ${total}`,
  attachmentRetryingShort: "Retrying",
  attachmentRetry: "Retry",
  attachmentWaitSenderOffline: "Sender is offline. It downloads when they are back",
  attachmentWaitNetworkOffline: "You are offline. It resumes when you are back online",
  attachmentWaitNoHolder: "Could not reach anyone holding this file. Trying again on its own",
  attachmentRetryStillWaiting: "Still no one to download from. It keeps trying on its own",
  attachmentRetryNothing: "Nothing to retry: this download is no longer waiting",
  attachmentCancelWait: "Cancel download",
  attachmentHeld: "On hold",
  attachmentNewcomerHeld: "Files like this from new members are held back for a while",

  editMessage: "Edit message",
  deleteMessage: "Delete message",
  saveEdit: "Save",
  cancelEdit: "Cancel edit",
  deleting: "Deleting…",

  composerPlaceholder: (channelName: string) => `Message #${channelName}`,
  send: "Send",
  sending: "Sending…",

  // Composer attachments (S7b2d, brief item 2).
  attachFiles: "Attach files",

  unreadCount: (display: string) => `${display} unread`,

  // Per-channel message search (S7b2d, brief item 1).
  searchOpen: "Search messages",
  searchClose: "Close search",
  searchQueryPlaceholder: (channelName: string) => `Search in #${channelName}`,
  searching: "Searching…",
  searchPrompt: "Search this channel's messages.",
  searchResultsEmpty: (query: string) => `No messages matched “${query}”.`,
  searchResultsErrorTitle: "Search unavailable",
  searchResultsLabel: (channelName: string) => `Search results in ${channelName}`,
  searchMore: "More results",
  searchPrevious: "Newer results",
  searchLoadingMore: "Loading more results…",
  searchQueryRejectionMessage: (
    reason: "empty" | "too_long" | "control_characters",
  ): string => {
    switch (reason) {
      case "empty":
        return "Enter a search query.";
      case "too_long":
        return "That search is too long.";
      case "control_characters":
        return "Remove special characters from the search.";
    }
  },

  // Members and invites (S7b2c, brief items 1-2).
  members: "Members",
  memberPanelTitle: "Members",
  memberPanelLoading: "Loading members…",
  memberPanelErrorTitle: "Members unavailable",
  memberPanelEmpty: "No members yet.",
  closePanel: "Close panel",

  // Kick, ban, unban and leave (S36a).
  memberActions: (name: string) => `Member actions for ${name}`,
  removeMember: "Remove from Space",
  removeMemberTitle: (name: string) => `Remove ${name} from this Space?`,
  removeMemberDetail:
    "They lose access to this Space's channels. A new invite lets them join again.",
  banMember: "Ban",
  banMemberTitle: (name: string) => `Ban ${name}?`,
  banMemberDetail:
    "They lose access and can't rejoin until unbanned.",
  leaveSpace: "Leave Space",
  leaveSpaceTitle: "Leave this Space?",
  leaveSpaceDetail: "You lose access to its channels. Only a new invite lets you join again.",
  leaveSpaceGone: "You are not in this Space any more.",
  memberGone: (name: string) => `${name} is no longer in this Space.`,
  bannedHeading: "Banned",
  unbanMember: "Unban",
  unbanMemberLabel: (name: string) => `Unban ${name}`,
  // The banned page of Space settings > Moderation (0.0.1 test #93).
  bansSearchLabel: "Find a banned person",
  bansSearchPlaceholder: "Search by name",
  bansUnknownPerson: "Name unavailable",
  bansEmpty: "No one is banned.",
  bansNoMatch: "No banned person has that name.",
  bansLoading: "Loading banned people",
  bansMeta: (date: string | null, by: string | null): string =>
    date !== null && by !== null ? `Banned ${date} by ${by}` : date !== null ? `Banned ${date}` : by !== null ? `Banned by ${by}` : "Banned",
  unbanTitle: (name: string) => `Unban ${name}?`,
  unbanDetail: "They can join the Space again with a new invite.",
  unbanned: (name: string) => `${name} was unbanned.`,
  spaceDepartedNotice: (name: string) => `You're no longer a member of ${name}.`,

  // P-MODERATION-SCALE: purges, prunes, slow mode and the new-member wait.
  deleteRecentMessages: "Delete recent messages",
  deleteRecentMessagesTitle: (name: string) => `Delete ${name}'s messages?`,
  deleteRecentMessagesDetail:
    "They disappear for everyone, with their attachments and reactions. This can't be undone.",
  deleteMessagesConfirm: "Delete messages",
  purgeWindowLabel: "Messages from",
  banPurgeLabel: "Also delete their messages",
  purgeWindows: {
    none: "Don't delete any",
    hour: "Last hour",
    day: "Last 24 hours",
    week: "Last 7 days",
    all: "All time",
  },
  purgeCounting: "Counting…",
  purgeCount: (count: number, formatted: string) =>
    `At least ${formatted} ${count === 1 ? "message" : "messages"} on this device.`,
  modifiedClientNote: "A modified app could keep copies.",
  pruneHeading: "Old messages",
  pruneHint: "Delete old messages in every channel to free space.",
  pruneOpen: "Delete old messages…",
  pruneTitle: "Delete old messages?",
  pruneDetail:
    "Messages older than this disappear for everyone, with their attachments. This can't be undone.",
  pruneAgeLabel: "Older than",
  pruneAges: { month: "30 days", quarter: "90 days", half: "6 months", year: "1 year" },
  pruneKeepPinned: "Keep pinned messages",
  pruneCount: (messages: string, attachments: string, oldest: string) =>
    `At least ${messages} messages and ${attachments} attachments on this device, the oldest from ${oldest}.`,
  pruneNothing: "Nothing that old on this device.",
  pruneTypePrompt: (space: string) => `Type ${space} to confirm`,
  slowModeLabel: "Slow mode",
  slowModeHint: "How long members wait between messages.",
  slowModeChoice: (seconds: number) =>
    seconds === 0
      ? "Off"
      : seconds < 60
        ? `${seconds}s`
        : seconds < 3_600
          ? `${seconds / 60}m`
          : `${seconds / 3_600}h`,
  newMemberWaitLabel: "New member wait",
  newMemberWaitHint:
    "How long new members wait to post. Day one also limits links, files and mentions.",
  newMemberWaitChoice: (minutes: number) => (minutes === 0 ? "Off" : `${minutes} minutes`),
  settingSaveFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Ayrıntı kodu:") ? reason : `Not saved. ${reason}`,
  waitTime: (minutes: number, seconds: number) =>
    minutes > 0 ? `${minutes}m ${String(seconds).padStart(2, "0")}s` : `${seconds}s`,
  composerTooFast: (wait: string) => `You are sending messages too fast. Wait ${wait}.`,
  composerSlowModeWait: (wait: string) => `Slow mode. You can send again in ${wait}.`,
  composerNewMemberWait: (wait: string) => `New members wait before posting: ${wait} left.`,
  composerSlowModeOn: (interval: string) => `Slow mode: ${interval}`,
  // #56: a newcomer's first day in a Space with a new-member wait, said before a send.
  newcomerLeft: (left: { unit: "hour" | "minute"; value: number }) => (left.unit === "hour" ? `${left.value} h` : `${left.value} min`),
  composerNewcomer: (left: string) => `New here: links, files and extra mentions unlock in ${left}`,
  composerNewcomerLink: (left: string) => `Links unlock in ${left}. Remove the link to send.`,
  composerNewcomerMentions: (left: string) => `Up to 3 mentions until ${left} pass. Remove some to send.`,
  attachNewcomer: (left: string) => `Files unlock in ${left}`,

  // The moderation pack: a member's timeout, removing several members at once, the raid shortcut and the join guard.
  timeoutMember: "Timeout",
  timeoutMemberTitle: (name: string) => `Time out ${name}?`,
  timeoutMemberDetail: "They can't send messages in this Space until it ends. You can end it early.",
  timeoutDurationLabel: "Length",
  timeoutDuration: (durationMs: number): string => {
    switch (durationMs) {
      case 60_000:
        return "60 seconds";
      case 300_000:
        return "5 minutes";
      case 600_000:
        return "10 minutes";
      case 3_600_000:
        return "1 hour";
      case 86_400_000:
        return "1 day";
      case 604_800_000:
        return "1 week";
      default:
        return `${Math.round(durationMs / 60_000)} minutes`;
    }
  },
  timeoutRemove: "Remove timeout",
  timeoutRemoved: (name: string) => `${name} can send messages again.`,
  timeoutFailed: (name: string) => `Could not change ${name}'s timeout`,
  memberTimedOut: (name: string) => `${name} is in timeout.`,
  timedOutBadge: (left: string) => `Timeout · ${left}`,
  timeoutLeft: (left: { unit: "day" | "hour" | "minute" | "second"; value: number }) =>
    `${left.value} ${{ day: "d", hour: "h", minute: "min", second: "s" }[left.unit]}`,
  composerTimedOut: (until: string) => `You're in timeout until ${until}.`,
  composerOnboardingPending: "Finish onboarding to post",
  selectMembers: "Select members",
  selectMembersDone: "Done selecting",
  selectionCount: (count: number) => `${count} selected`,
  selectMemberLabel: (name: string) => `Select ${name}`,
  massRemove: "Remove",
  massRemoveTitle: (count: number) =>
    count === 1 ? "Remove 1 member from this Space?" : `Remove ${count} members from this Space?`,
  massBanTitle: (count: number) => (count === 1 ? "Ban 1 member?" : `Ban ${count} members?`),
  massRemoveConfirm: (count: number) => (count === 1 ? "Remove 1 member" : `Remove ${count} members`),
  massBanConfirm: (count: number) => (count === 1 ? "Ban 1 member" : `Ban ${count} members`),
  massRemoved: (count: number) => (count === 1 ? "1 member removed." : `${count} members removed.`),
  massBanned: (count: number) => (count === 1 ? "1 member banned." : `${count} members banned.`),
  massSkippedLine: (total: number, details: string) => `${total} skipped. ${details}`,
  massSkipReasons: {
    notAllowed: "Not allowed",
    privileged: "Admins and moderators",
    notMember: "No longer members",
    alreadyBanned: "Already banned",
  },
  raidLabel: "Ban recent joins",
  raidHint: "Ban everyone who joined in this time. Handy during a raid.",
  raidWindow: (minutes: number) =>
    minutes < 60 ? `Last ${minutes} minutes` : minutes === 60 ? "Last hour" : `Last ${minutes / 60} hours`,
  raidAction: "Ban…",
  raidNone: "No one joined in that time.",
  raidBanTitle: (count: number) =>
    `Ban ${count} ${count === 1 ? "person" : "people"} who joined recently?`,
  lockdownLabel: "Lockdown",
  lockdownHint: "While this is on, every new join is refused.",
  joinRateLabel: "Join limit",
  joinRateHint: "Joins past the limit wait for approval.",
  joinRateChoice: (joins: number) => (joins === 0 ? "Off" : `${joins} joins`),
  joinRateWindowLabel: "Limit period",
  joinRateWindowChoice: (minutes: number) =>
    minutes === 60 ? "1 hour" : minutes === 1 ? "1 minute" : `${minutes} minutes`,

  // Roles and the Admin class (S36b, owner decision 30).
  adminBadge: "Admin",
  memberRolesLabel: (name: string) => `Roles held by ${name}`,
  moreRoles: (names: string) => `More roles: ${names}`,
  memberMenuLabel: "Member actions",
  memberRolesMenu: "Roles",
  memberRoleFailed: (roleName: string) => `Could not change ${roleName}`,
  manageRoles: "Manage roles",
  manageRolesLabel: (name: string) => `Manage roles for ${name}`,
  memberRolesEmpty: "No roles yet. Create one in Space settings.",
  roleAssignTitle: (name: string, role: string) => `Give ${role} to ${name}?`,
  roleAssignDetail: (role: string) => `They get every permission ${role} carries.`,
  roleAssignConfirm: "Give role",
  roleRemoveTitle: (name: string, role: string) => `Remove ${role} from ${name}?`,
  roleRemoveDetail: (role: string) => `They lose every permission ${role} carries.`,
  roleRemoveConfirm: "Remove role",
  roleNotGrantableHint: "It has a permission you don't hold.",
  roleUpdating: "Saving…",
  makeAdmin: "Make Admin",
  makeAdminTitle: (name: string) => `Make ${name} an Admin?`,
  makeAdminDetail:
    "Admins have every permission. Only you can remove them.",
  removeAdmin: "Remove Admin",
  removeAdminTitle: (name: string) => `Remove ${name} as an Admin?`,
  removeAdminDetail:
    "They keep only the permissions their roles and this Space's defaults give them.",
  // P-SPACE-AUTHZ section 4: a role manager cuts what a member still does with what a change took.
  // A member's person actions, for every reader.
  memberMessage: "Message",
  memberAddFriend: "Add friend",
  memberAddFriendSending: "Sending request…",
  memberBlock: "Block…",
  memberUnblock: "Unblock…",
  memberRemoveFriend: "Remove friend…",
  // Ownership offer (ADR 0063): the owner offers the Space to another member; nothing moves until they accept.
  offerOwnership: "Offer ownership",
  offerOwnershipEllipsis: "Offer ownership…",
  offerOwnershipTitle: (space: string, name: string) => `Offer ${space} to ${name}?`,
  offerOwnershipDetail: (_name: string) =>
    `They can accept and become the owner. Until then you stay the owner; once they accept, you lose your owner rights and they can remove your Admin status.`,
  offerInviteWarning:
    "Invite links and codes you made stop working after they accept unless you keep permission to invite people.",
  offerContinue: "Continue",
  offerConfirmTitle: (space: string) => `Offer ${space} ownership?`,
  offerConfirmDetail: (name: string) => `Nothing changes until ${name} accepts.`,
  // The words before and after the quoted name the owner types (the Space's, else the heir's).
  offerTypeBefore: (_kind: "space" | "owner") => "Type",
  offerTypeAfter: (kind: "space" | "owner") =>
    kind === "space" ? "to offer it." : "to offer it to them.",
  offerDone: (name: string, space: string) => `Offered ${space} to ${name}.`,
  offerRejected: "Only the owner can offer this Space, and only to another member.",
  memberNoLongerMember: (name: string) => `${name} is no longer a member of this Space.`,
  offerSelf: "You cannot offer the Space to yourself.",
  offerStale: "Ownership of this Space changed meanwhile.",
  offeredToWaiting: (name: string) => `Offered to ${name}: waiting for them to accept`,
  offerWithdraw: "Withdraw",
  offerWithdrawn: "Ownership offer withdrawn.",
  ownershipOfferFrom: (owner: string, space: string) =>
    `${owner} offered you ownership of ${space}`,
  ownershipAccept: "Accept ownership",
  ownershipAcceptTitle: (space: string) => `Accept ownership of ${space}?`,
  ownershipAcceptDetail:
    "Ownership changes hands now. You cannot give it back on your own.",
  ownershipAccepted: (space: string) => `You now own ${space}.`,
  ownershipDecline: "Decline",
  ownershipDeclined: "Ownership offer declined.",
  rolesLoading: "Loading roles…",
  rolesEmpty: "No roles yet.",
  createRole: "Create role",
  createRoleTitle: "Create a role",
  editRoleLabel: (name: string) => `Edit ${name}`,
  editRoleTitle: (name: string) => `Edit ${name}`,
  deleteRole: "Delete",
  deleteRoleLabel: (name: string) => `Delete ${name}`,
  deleteRoleTitle: (name: string) => `Delete the ${name} role?`,
  deleteRoleDetail: "Everyone who holds it loses its permissions. This can't be undone.",
  roleNameLabel: "Role name",
  roleNameRequired: "Enter a role name.",
  roleNameInvalid: "Use a shorter name without special characters.",
  roleMemberCount: (count: number) => (count === 1 ? "1 member" : `${count} members`),
  rolePermissionSummary: (labels: readonly string[], more: number): string => {
    if (labels.length === 0) return "No permissions";
    const named = labels.join(", ");
    return more > 0 ? `${named} +${more} more` : named;
  },
  permissionNotHeldHint: "You don't hold this permission, so you can't grant it.",
  roleAllPermissions: "All permissions",
  roleAllPermissionsDetail: "Selects every permission. Only the Space owner can appoint Admins.",
  roleMaskRestrictedTitle: "Cannot save role",
  roleMaskRestricted: "To save, remove selected permissions you do not hold, or ask someone who holds them.",
  roleAllPermissionsNotHeld: "You need every permission to use this shortcut.",
  permissionGroupLabel: (group: "general" | "voice" | "moderation" | "management"): string => {
    switch (group) {
      case "general":
        return "General";
      case "voice":
        return "Voice";
      case "moderation":
        return "Moderation";
      case "management":
        return "Management";
    }
  },
  permissionLabel: (permission: ScopedPermission): string => {
    switch (permission) {
      case "add_reactions":
        return "Add reactions";
      case "attach_files":
        return "Attach files";
      case "view_channel":
        return "View channels";
      case "send_message":
        return "Send messages";
      case "join_voice":
        return "Join voice";
      case "speak":
        return "Speak";
      case "stream":
        return "Stream";
      case "use_soundboard":
        return "Use the soundboard";
      case "delete_others_messages":
        return "Delete others' messages";
      case "kick":
        return "Remove members";
      case "ban":
        return "Ban members";
      case "unban":
        return "Unban members";
      case "invite":
        return "Invite people";
      case "install_app":
        return "Install apps";
      case "manage_channels":
        return "Manage channels";
      case "manage_expressions":
        return "Manage expressions";
      case "manage_roles":
        return "Manage roles";
      case "manage_sounds":
        return "Manage sounds";
      case "manage_space":
        return "Manage Space";
      case "mirror_space":
        return "Mirror this Space";
      case "edit_info":
        return "Edit Space details";
      case "moderate_members":
        return "Time out members";
      case "moderate_messages":
        return "Moderate messages";
      case "pin_messages":
        return "Pin messages";
      case "create_threads":
        return "Start threads";
      case "send_in_threads":
        return "Send in threads";
      case "manage_threads":
        return "Manage threads";
    }
  },

  // Private, read-only and announcement channels (S36c, owner decisions 32 and 34).
  privateChannel: "Private channel",
  channelGranteesLegend: "Who can read and write",
  granteeEveryone: "Everyone",
  granteeDeletedRole: "Deleted role",
  granteeYou: (name: string) => `${name} (you)`,
  channelModeLabel: (mode: "read_write" | "read_only"): string =>
    mode === "read_write" ? "Read and write" : "Read only",
  readOnlyChannelNote: "You can read this channel but not post in it.",
  channelSettings: "Channel settings",
  channelSettingsTitle: (channelName: string) => `#${channelName} settings`,
  channelAccessHeading: "Access",
  channelAccessLoading: "Loading access…",
  channelAccessPrivateNote:
    "Private: only these people, the owner and Admins can read it.",
  channelAccessOpenNote: "Every member can read this channel.",
  revokeAccess: "Remove",
  revokeAccessLabel: (name: string) => `Remove access for ${name}`,
  revokeAccessTitle: (name: string) => `Remove access for ${name}?`,
  revokeAccessDetail:
    "They lose access unless a role or Admin status still allows it.",
  addAccessHeading: "Add access",
  addAccessGranteeLabel: "Member or role",
  addAccessGranteePlaceholder: "Choose who…",
  addAccessGranteeRequired: "Choose a member or role.",
  addAccessModeLabel: "Permission",
  addAccess: "Add",
  addAccessNoneLeft: "Everyone who could be added already has access.",
  addAccessRule: "Add rule",
  editAccessLabel: (name: string) => `Edit access for ${name}`,
  editAccessTitle: (name: string) => `Access for ${name}`,
  saveAccess: "Save",
  editAccessNeedsAnotherGrant: "Keep another access rule for yourself before editing this rule.",
  addAccessHistoryLabel: "Can see earlier messages",

  // A channel's permission rules (7f): what a role or everyone may add, attach, pin or stream here.
  channelPermissionsHeading: "Permissions",
  channelPermissionsLoading: "Loading permissions…",
  channelPermissionsEmpty: "No rules. Members use the Space's permissions here.",
  addPermissionRuleHeading: "Add permission rule",
  permissionRuleTargetLabel: "Role or everyone",
  permissionRuleTargetRequired: "Choose a role or everyone.",
  editPermissionRuleLabel: (name: string) => `Edit permissions for ${name}`,
  editPermissionRuleTitle: (name: string) => `Permissions for ${name}`,
  permissionChoiceLabel: (choice: "inherit" | "allow" | "deny"): string => {
    switch (choice) {
      case "inherit":
        return "Default";
      case "allow":
        return "Allow";
      case "deny":
        return "Deny";
    }
  },
  permissionRuleAllowed: (labels: string) => `Allow: ${labels}`,
  permissionRuleDenied: (labels: string) => `Deny: ${labels}`,
  removePermissionRule: "Remove",
  removePermissionRuleLabel: (name: string) => `Remove the rule for ${name}`,
  removePermissionRuleTitle: (name: string) => `Remove the rule for ${name}?`,
  removePermissionRuleDetail: "Permissions in this channel go back to what the Space gives.",
  removeCategoryPermissionRuleDetail: "Permissions in this category go back to what the Space gives.",
  categoryPermissionsTitle: (name: string) => `Permissions of ${name}`,
  categoryPermissionsEmpty: "No rules. Channels synced with this category use the Space's permissions.",
  // A channel's standing against its category's permissions (synced or its own).
  syncWithCategory: "Sync with category",
  syncWithCategoryTitle: (channel: string, category: string) => `Sync #${channel} with ${category}?`,
  syncWithCategoryDetail: "The channel's own permission rules are replaced by the category's.",
  syncWithCategoryConfirm: "Sync",
  syncedWithCategoryToast: "Synced with the category",
  permissionsSyncedWith: (category: string) => `Synced with ${category}`,
  permissionsFollowTip: "A channel follows a category only after you apply it. Moving it changes nothing.",
  permissionsFollows: (name: string, archived: boolean): string => (archived ? `Follows ${name} (deleted)` : `Follows ${name}`),
  keepOwn: "Keep as own",
  keepOwnTitle: (channel: string) => `Keep #${channel}'s permissions as its own?`,
  keepOwnDetail: "Nothing changes for members now. Later changes to the category stop reaching the channel.",
  keptOwnToast: "Permissions are now the channel's own",
  moveSyncTitle: (category: string) => `Apply ${category}'s settings?`,
  moveSyncDetail: "Moving a channel never changes who can do what. Apply the category's settings, or keep the channel's permissions as they are.",
  moveKeepPermissions: "Keep permissions",
  permissionsOwn: "Own permissions",
  attachFilesNotAllowed: "You can't attach files in this channel.",

  copyLink: "Copy link",
  copied: "Copied",
  copyFailed: "Couldn't copy to the clipboard.",

  joinWithLink: "Join with a code or link",
  joinWithLinkTitle: "Join a Space",
  joinPreviewInviteOnly: "This Space requires a personal invitation.",
  // The join screen's preview notice: the preview loads only when asked; Join never waits for it.
  joinPreviewNotice: {
    loading: "Loading Space…",
    failed: "Couldn't load the preview. You can still join.",
    previewsOff: "Link previews are off in Settings, so the Space's details aren't loaded. You can still join.",
    privateMode: "Private mode is on, so no preview is loaded. You can still join.",
    stillJoin: "You can still join.",
    retry: "Try again",
  },
  spaceFull: "This Space is full",
  joinLinkRequired: "Enter an invite code or paste a link.",
  joinDisplayNameLabel: "Name for the owner",
  joinDisplayNameHint: "Shown only if joining needs the owner's approval.",
  joinNoteLabel: "Note to the owner",
  joinNoteTooLong: "This note is too long.",
  joinHistoryLabel: "History",
  joinHistoryLast7Days: "7 days",
  joinHistoryLast30Days: "30 days",
  joinHistoryLast90Days: "90 days",
  joinHistoryAll: "All",
  join: "Join",
  joining: "Joining…",
  close: "Close",

  // Join policy, join link and requests (S7b2c, brief item 3, owner decision 23).
  spaceSettings: "Space settings",
  mirrorOnDevice: "Mirror on this device",
  mirrorBadge: "Mirror",
  mirrorBadgeHelp: "Keeps this Space's history and files available.",
  mirrorIndicator: "This device keeps this Space available for others",
  mirrorEnable: "Enable mirror",
  mirrorHelp: "Keeps this Space's history and files here for members. Yappers must stay running.",
  mirrorNotSaved: "The mirror setting wasn't saved. Try again.",
  grantBotMirror: "Allow this bot to mirror the Space",
  mirrorRole: "Mirror Space",
  mirrorSpacePermissionDescription: "Can keep a full copy of this Space and share it with members.",
  mirrorNotPermitted: "Your role doesn't allow mirroring this Space.",
  mirrorRevoked: "Mirroring stopped: your role no longer allows it.",
  mirrorLimit: "Storage limit",
  mirrorLimitUnlimited: "Unlimited",
  mirrorLimitCustom: "Custom",
  mirrorLimitCustomLabel: "Custom limit",
  mirrorLimitCustomRange: "At least 1 GB",
  mirrorUsage: (held: string, limit: string): string => `${held} of ${limit} on this device`,
  mirrorUsageUnlimited: (held: string): string => `${held} on this device (Unlimited)`,
  mirrorAtLimit: "Mirror limit reached: no new files are kept for this Space.",
  mirrorOffTitle: "Turn off the mirror?",
  mirrorOffHelp: "This device stops keeping and sharing this Space's history and files.",
  mirrorTurnOff: "Turn off mirror",
  mirrorFreeKept: (size: string): string => `Also delete the ${size} kept for this Space`,
  mirrorFreed: (size: string): string => `Deleted the ${size} kept for this Space.`,
  mirrorPausedDiskFull: "Mirroring paused: this disk is almost full.",
  wakerOnDevice: "Wake sleeping members",
  wakerHelp: "Sends a content-free wake through each sleeping member's own mailbox while this device is open.",
  wakerNotSaved: "The wake switch wasn't saved. Try again.",
  wakerNotPermitted: "Your role doesn't allow waking this Space's members.",
  keysNeedUpdate: "Keys aren't rotated after removals here until you update Yappers. Update, or ask the owner to rotate them.",
  settingsPanelTitle: "Space settings",
  joinPolicyHeading: "Who can join",
  joinPolicyLoading: "Loading join policy…",
  joinPolicyLabel: (policy: "invite_only" | "approval" | "open"): string => {
    switch (policy) {
      case "invite_only":
        return "Invite only";
      case "approval":
        return "Link, then approval";
      case "open":
        return "Anyone with a link";
    }
  },
  joinLinkCreate: "Create join link",
  joinSettingsOpen: "Joining settings",
  joinLinkCreating: "Creating join link…",
  joinLinkUnavailable: "Set the policy to allow links before creating one.",
  // Join links as records (6e E1): their own expiry, use limit and approval.
  joinLinkExpiryLabel: "Expires after",
  joinLinkExpiry: (lifetimeMs: number | null): string => {
    if (lifetimeMs === null) return "Never";
    const hours = lifetimeMs / 3_600_000;
    if (hours < 1) return `${Math.round(hours * 60)} minutes`;
    if (hours < 24) return hours === 1 ? "1 hour" : `${hours} hours`;
    return hours === 24 ? "1 day" : `${hours / 24} days`;
  },
  joinLinkUsesLabel: "Max uses",
  joinLinkUses: (uses: number | null): string =>
    uses === null ? "No limit" : uses === 1 ? "1 use" : `${uses} uses`,
  joinLinkApprovalLabel: "Approve each join",
  joinLinksHeading: "Active links",
  joinLinksLoading: "Loading links…",
  joinLinkUsed: (uses: number, maxUses: number | null): string =>
    maxUses === null
      ? `Used ${uses} ${uses === 1 ? "time" : "times"}`
      : `${uses} of ${maxUses} uses`,
  joinLinkLeft: (remaining: Remaining | null): string => {
    if (remaining === null) return "No expiry";
    switch (remaining.unit) {
      case "expired":
        return "Expired";
      case "minutes":
        return `${remaining.count} min left`;
      case "hours":
        return `${remaining.count} h left`;
      case "days":
        return `${remaining.count} ${remaining.count === 1 ? "day" : "days"} left`;
    }
  },
  joinLinkStopped: "No longer works",
  joinLinkNeedsApproval: "Approval",
  joinLinkOtherDevice: "Made on another device",
  joinLinkCopyLabel: (index: number): string => `Copy link ${index}`,
  joinLinkRevoke: "Revoke",
  joinLinkRevokeLabel: (index: number): string => `Revoke link ${index}`,
  joinLinkRevokeTitle: "Revoke this link?",
  joinLinkRevokeDetail: "Nobody can join with it after this.",
  joinLinkRevokeConfirm: "Revoke link",
  joinSurge: (joins: number, until: string): string =>
    `Possible raid: ${joins} joins in the last hour. Link joins need approval until ${until}.`,

  // New member history policy (S35d, owner decision 55).
  historyPolicyHeading: "Message history",
  historyPolicyLoading: "Loading history setting…",
  historyPolicyLabel: "Show history to new members",
  historyPolicyHint: "Off: new members see only messages after they join.",

  joinRequestsLoading: "Loading requests…",
  joinRequestsErrorTitle: "Requests unavailable",
  joinRequestsEmpty: "No pending requests.",
  joinRequestsRefused: (count: number, when: string | null): string => {
    const base = count === 1
      ? "1 request was turned away because the list was full."
      : `${count} requests were turned away because the list was full.`;
    return when === null ? base : `${base} Last one ${when}.`;
  },
  joinRequestUnnamed: "Someone",
  approveRequest: "Approve",
  denyRequest: "Deny",
  // #35: the requests this device sent, in the Spaces list; #36: the requests an approver sees.
  pendingJoinsTitle: "Requests sent",
  pendingJoinWaiting: "Waiting for approval",
  pendingJoinWaitingForMember: "Waiting for a member",
  pendingJoinDeclined: "Request declined",
  pendingJoinHoverWaiting: "Waiting for someone to let you in",
  pendingJoinHoverWaitingForMember: "Waiting for a member to come online to let you in",
  pendingJoinHoverDeclined: "Your request was declined",
  pendingJoinUnnamed: "A Space",
  pendingJoinCancel: "Cancel request",
  pendingJoinDismiss: "Dismiss",
  pendingJoinCancelTitle: (name: string) => `Cancel your request to join ${name}?`,
  pendingJoinCancelDescription: "You can ask again with the same code or link.",
  joinRequestSent: "Request sent",
  joinRequestSentDetail: "The Space shows in your list while it waits for approval.",
  joinQueued: "Join queued",
  joinQueuedDetail: "We'll ask again when a member comes online.",
  joinDeclined: (name: string) => `${name} declined your request`,
  openSpace: "Open",
  joinRequestsReview: "Review",
  joinRequestsTitle: "Join requests",
  joinRequestsCount: (count: number) => (count === 1 ? "1 join request" : `${count} join requests`),
  approveAllRequests: (count: number) => `Approve all (${count})`,
  approveAllTitle: (count: number) => (count === 1 ? "Approve 1 request?" : `Approve ${count} requests?`),
  approveAllDescription: "Each person joins the Space now.",
  // #52: the person-or-role picker.
  searchPersonOrRolePlaceholder: "Search people or roles",
  searchPersonPlaceholder: "Search people",
  searchPersonHint: "Type a name to find people.",
  searchingMembers: "Searching…",
  searchMembersFailed: "Results could not load. Try again.",
  searchNoMatch: "No matches.",
  searchShowMore: "Show more",
  removeGrantee: (name: string) => `Remove ${name}`,

  // Space avatar (S7b2c, brief item 4, owner decision 22).
  spaceAvatarLabel: (name: string) => `${name} icon`,
  setAvatar: "Set icon",
  changeAvatar: "Change icon",
  removeAvatar: "Remove icon",

  // Categories and channel ordering (S7b2c, brief item 5).
  manageCategories: "Manage categories",
  manageCategoriesTitle: "Manage categories",
  newCategoryNameLabel: "New category name",
  categoryNameRequired: "Enter a category name.",
  createCategory: "Create category",
  categoriesEmpty: "No categories yet.",
  categoryChannelCount: (count: number) => (count === 1 ? "1 channel" : `${count} channels`),
  archiveCategory: "Archive",
  moveChannelUp: "Move channel up",
  moveChannelDown: "Move channel down",
  moveChannelToCategory: "Move to category",

  // Text and voice channels (plan slice V9, owner decision 43); the type cards' own words are in
  // `createForms` (`channelKindLabel`).
  channelTypeLegend: "Channel type",

  // The Spaces route rebuilt on the shell (plan 7.9, design-system 10.2 and 10.8).
  noSpacesNavNote: "Spaces you create or join appear in the switcher.",
  pickChannelTitle: "Pick a channel",
  noChannelsTitle: "No channels yet",
  channelMissingTitle: "This channel isn't here",
  channelMissingDescription: "It was deleted, or you no longer have access to it.",
  spaceDepartedTitle: "No longer a member",
  invitePeople: "Invite people",
  markAllRead: "Mark all as read",
  markAllReadFailed: "Couldn't mark the Space as read.",
  spaceMenu: (name: string) => `${name} menu`,
  changeBackdrop: "Change backdrop…",
  backdropTitle: (name: string) => `Backdrop for ${name}`,
  backdropDescription: "Only on this device.",
  backdropLegend: "Backdrop",
  backdropSave: "Save backdrop",
  optional: "Optional",
  channelActions: (channelName: string) => `Actions for #${channelName}`,
  moveFailed: (channelName: string) => `Couldn't move #${channelName}`,
  privateLabel: "Private",
  readOnlyLabel: "Read only",
  timelineDegradedTitle: "Couldn't refresh channel",
  removedMemberMayRead: "A removed member may still read new messages here until an admin is online.",
  channelStartLine: "This is the start of the channel.",
  channelStartDivider: (channelName: string) => `Start of #${channelName}`,
  groupStartDivider: (groupName: string) => `Start of ${groupName}`,
  groupStartWelcome: (groupName: string) => `Welcome to ${groupName}`,
  groupStartLine: "This is the start of the group.",
  authorYou: "You",
  today: "Today",
  yesterday: "Yesterday",
  jumpToNewest: (count: number) =>
    count === 0 ? "Jump to newest" : count === 1 ? "1 new message" : `${count} new messages`,
  newMessagesDivider: "New messages",
  newMessageAnnouncement: (name: string, text: string) => `${name}: ${text}`,
  olderFailed: "Couldn't load older messages.",
  newerFailed: "Couldn't load newer messages.",
  messageActions: "Message actions",
  copyText: "Copy text",
  deleteMessageTitle: "Delete this message?",
  deleteMessageDetail: (channelName: string) =>
    `It's removed for everyone in #${channelName}.`,
  deleteFailed: "Couldn't delete the message",

  // Polls.
  pollCreate: "Create poll",
  pollQuestion: "Question",
  pollOption: "Option",
  pollAddOption: "Add option",
  pollRemoveOption: "Remove option",
  pollSingleChoice: "Single choice",
  pollMultipleChoice: "Multiple choice",
  pollShowVoters: "Show who voted",
  pollShowVotersNote: "Off shows counts only. Votes are still signed, so members who inspect can see who voted.",
  pollCountsOnly: "Counts only",
  pollNoEnd: "No end",
  pollOneHour: "1 hour",
  pollOneDay: "1 day",
  pollThreeDays: "3 days",
  pollOneWeek: "1 week",
  pollVotes: (count: number) => count === 1 ? "1 vote" : `${count} votes`,
  pollVoters: "Voters",
  pollEnded: "Ended",
  pollEnd: "End poll",
  pollEndTitle: "End this poll?",
  pollEndDetail: "No one can vote after this. Results stay visible.",
  pollFailed: "Couldn't update the poll",
  pollCreateFailed: "Couldn't create the poll",
  pollVotersLoading: "Loading voters…",
  pollVotersEmpty: "No one chose this option yet.",
  pollLoadMore: "Load more",
  pollVotersFailed: "Couldn't load the voters.",
  pollOptionAria: (option: string, count: number, percent: number) => `${option}, ${count === 1 ? "1 vote" : `${count} votes`}, ${percent} percent`,
  pollEndsIn: (label: string) => `Ends in ${label}`,
  pollCreateAction: "Create",
  pollCounter: (used: number, max: number) => `${used}/${max}`,

  // Reactions and pins (S42d).
  reactionsLabel: "Reactions",
  addReaction: "Add reaction",
  reactionPickerLabel: "Pick a reaction",
  reactionChipLabel: (emoji: string, count: number, mine: boolean) =>
    `${emoji} ${count === 1 ? "1 reaction" : `${count} reactions`}${mine ? ", including yours" : ""}`,
  reactorsLoading: "Loading who reacted…",
  reactorsFailed: "Couldn't load who reacted.",
  reactors: (names: readonly string[], more: number, emoji: string) =>
    `${names.join(", ")}${more > 0 ? ` and ${more} more` : ""} reacted with ${emoji}`,
  reactionFailed: "Couldn't update your reaction",
  pinMessage: "Pin message",
  unpinMessage: "Unpin message",
  pinnedMarker: "Pinned",
  pinFailed: "Couldn't pin the message",
  unpinFailed: "Couldn't unpin the message",
  pinnedMessages: "Pinned messages",
  pinnedPanelTitle: (channelName: string) => `Pinned in #${channelName}`,
  pinnedListLabel: (channelName: string) => `Pinned messages in #${channelName}`,
  pinnedClose: "Close pinned messages",
  pinnedLoading: "Loading pinned messages…",
  pinnedErrorTitle: "Couldn't load pins",
  pinnedEmpty: "No pinned messages in this channel yet.",
  pinnedMore: "Show more",
  pinnedLoadingMore: "Loading more pins…",
  pinnedMoreFailed: "Couldn't load more pins.",
  messageSentDescription: "On this device; not delivered to anyone yet",
  messageDeliveredDescription: "Delivered to a device of another person",
  counter: (value: string, max: string) => `${value} / ${max}`,
  sendFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Ayrıntı kodu:") ? reason : `Couldn't send. ${reason}`,
  sent: "Sent",
  // A message the send queue still holds (MC3 finding F2).
  messageQueued: "Waiting to send",
  messageSending: "Sending",
  messageNotSent: "Not sent",
  discardMessage: "Discard",
  editingMessage: "Editing message",
  keyEscape: "Esc",
  keyEnter: "Enter",
  editHintCancel: "to cancel,",
  editHintSave: "to save",
  editedMessageDeleted: "This message was deleted",
  composerLabel: (channelName: string) => `Message #${channelName}`,
  searchClear: "Clear search",
  searchResultsTitle: (channelName: string) => `Results in #${channelName}`,
  searchResultCount: (count: number) => (count === 1 ? "1 result" : `${count} results`),
  searchNoneYet: "No matches yet. Older messages are left to search.",
  searchNoMore: "No more results",
  searchMoreFailed: "Couldn't load more results.",
  searchJumpFurther: "This message is further back than the loaded history.",
  searchKeepLoading: "Keep loading",
  searchJumpMissing: "This message is no longer in the channel's history.",
  searchJumpFailed: "Couldn't load older messages. Try again.",
  // Messages from someone the reader blocked (plan slice S40): collapsed until shown.
  blockedMessages: (count: number) =>
    count === 1 ? "1 message from someone you blocked" : `${count} messages from someone you blocked`,
  blockedShow: "Show",
  blockedHide: "Hide",
  spaceMenuUnnamed: "Space menu",
  channelMoved: (channelName: string) => `Moved #${channelName}`,
  emptyChannelWelcome: (channelName: string) => `Welcome to #${channelName}`,
  emptyChannelText: "This is the start of the channel.",
  emptyChannelCaption: "No messages yet. Say hello.",
  attachmentSavedOffline: "On device",

  errorMessage: (code: string | null): string => commandErrorMessage("en", code, "scopedSpaces.errorMessage"),
} as const;
