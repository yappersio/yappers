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

import { platformVaultErrorMessage } from "./feedback";
import { shortCodeErrorMessage } from "./shortCodes";

export const scopedSpacesMessages = {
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
  dashboardPeopleMore: (count: string) => `and ${count} more`,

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
    "The Space or channel in this link could not be recognized on this device.",
  backToSpaces: "Back to Spaces",

  timelineLoading: "Loading messages…",
  timelineErrorTitle: "Messages unavailable",
  timelineLabel: (channelName: string) => `Messages in ${channelName}`,
  loadOlder: "Load older messages",
  loadingOlder: "Loading older messages…",
  loadingNewer: "Loading newer messages…",

  editedMarker: "(edited)",
  // The Space double tick (plan slice M07e2, owner decision 57): never a
  // claim that the message was read.
  messageSent: "Sent",
  messageDelivered: "Delivered",
  deletedMessage: "Message deleted",
  keyPendingMessage: "Waiting for the decryption key…",
  contentPendingMessage: "Message content is still downloading…",
  malformedMessage: "This message could not be displayed.",
  emptyMessageContent: "(no content)",

  // Received attachments (S7b2d, brief item 3).
  attachmentSave: "Save…",
  attachmentSaving: "Saving…",
  attachmentSaved: (destination: string) => `Saved to ${destination}`,
  attachmentDownload: "Download",
  attachmentDownloading: "Downloading…",
  attachmentPending: "Waiting…",
  attachmentUnavailable: "Unavailable",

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
  searchLoadingMore: "Loading more results…",
  searchQueryRejectionMessage: (
    reason: "empty" | "too_long" | "control_characters",
  ): string => {
    switch (reason) {
      case "empty":
        return "Enter a search query.";
      case "too_long":
        return "That search is too long: keep it under 256 bytes.";
      case "control_characters":
        return "Remove control characters from the search.";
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
    "They lose access to this Space's channels and can't join again until they're unbanned.",
  leaveSpace: "Leave Space",
  leaveSpaceTitle: "Leave this Space?",
  leaveSpaceDetail: "You lose access to its channels. Only a new invite lets you join again.",
  leaveSpaceGone: "You are not in this Space any more.",
  memberGone: (name: string) => `${name} is no longer in this Space.`,
  leavingSpace: "Leaving…",
  bannedHeading: "Banned",
  unbanMember: "Unban",
  unbanMemberLabel: (name: string) => `Unban ${name}`,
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
  newMemberWaitHint: "How long new members wait before posting.",
  newMemberWaitChoice: (minutes: number) => (minutes === 0 ? "Off" : `${minutes} minutes`),
  settingSaveFailed: (reason: string) => `Not saved. ${reason}`,
  waitTime: (minutes: number, seconds: number) =>
    minutes > 0 ? `${minutes}m ${String(seconds).padStart(2, "0")}s` : `${seconds}s`,
  composerTooFast: (wait: string) => `You are sending messages too fast. Wait ${wait}.`,
  composerSlowModeWait: (wait: string) => `Slow mode. You can send again in ${wait}.`,
  composerNewMemberWait: (wait: string) => `New members wait before posting: ${wait} left.`,
  composerSlowModeOn: (interval: string) => `Slow mode: ${interval}`,

  // Roles and the Admin class (S36b, owner decision 30).
  adminBadge: "Admin",
  memberRolesLabel: (name: string) => `Roles held by ${name}`,
  manageRoles: "Manage roles",
  manageRolesLabel: (name: string) => `Manage roles for ${name}`,
  memberRolesEmpty: "No roles yet. Create one in Space settings.",
  roleNotGrantableHint: "It has a permission you don't hold.",
  roleUpdating: "Saving…",
  makeAdmin: "Make Admin",
  makeAdminTitle: (name: string) => `Make ${name} an Admin?`,
  makeAdminDetail:
    "Admins hold every permission in this Space. Only you can remove them as Admins.",
  removeAdmin: "Remove Admin",
  removeAdminTitle: (name: string) => `Remove ${name} as an Admin?`,
  removeAdminDetail:
    "They keep only the permissions their roles and this Space's defaults give them.",
  // P-SPACE-AUTHZ section 4: a role manager cuts what a member still does with what a change took.
  cutUse: "Cut use of the last role change",
  cutUseTitle: (name: string) => `Cut ${name}'s use of the last role change?`,
  cutUseDetail: "What that change took away stops working for them in every channel now.",
  cutUseConfirm: "Cut use",
  // A member's person actions, for every reader.
  memberMessage: "Message",
  memberAddFriend: "Add friend",
  memberAddFriendSending: "Sending request…",
  memberBlock: "Block…",
  memberUnblock: "Unblock…",
  memberRemoveFriend: "Remove friend…",
  // Ownership transfer (S38): the owner hands the Space to another member.
  transferOwnership: "Transfer ownership",
  transferOwnershipEllipsis: "Transfer ownership…",
  transferOwnershipTitle: (space: string, name: string) => `Transfer ${space} to ${name}?`,
  transferOwnershipDetail: (name: string) =>
    `You lose your owner rights. ${name} becomes the owner and can remove your Admin status.`,
  transferContinue: "Continue",
  transferConfirmTitle: (space: string) => `Hand ${space} over for good?`,
  transferConfirmDetail: (name: string) => `Only ${name} can give ownership back to you.`,
  // The words before and after the quoted name the owner types (the Space's, else the new owner's).
  transferTypeBefore: (_kind: "space" | "owner") => "Type",
  transferTypeAfter: (_kind: "space" | "owner") => "to transfer it.",
  transferDone: (name: string, space: string) => `${name} now owns ${space}.`,
  transferRejected: "Only the owner can transfer this Space, and only to another member.",
  transferNotMember: (name: string) => `${name} is no longer a member of this Space.`,
  transferStale: "Ownership of this Space changed meanwhile.",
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
  roleNameInvalid: "Use at most 100 bytes and no control characters.",
  roleMemberCount: (count: number) => (count === 1 ? "1 member" : `${count} members`),
  rolePermissionSummary: (labels: readonly string[], more: number): string => {
    if (labels.length === 0) return "No permissions";
    const named = labels.join(", ");
    return more > 0 ? `${named} +${more} more` : named;
  },
  permissionNotHeldHint: "You don't hold this permission, so you can't grant it.",
  roleAllPermissions: "All permissions",
  roleAllPermissionsDetail: "Selects every permission. Only the Space owner can appoint Admins.",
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
      case "manage_channels":
        return "Manage channels";
      case "manage_roles":
        return "Manage roles";
      case "manage_space":
        return "Manage Space";
      case "moderate_messages":
        return "Moderate messages";
      case "pin_messages":
        return "Pin messages";
    }
  },

  // Private, read-only and announcement channels (S36c, owner decisions 32 and 34).
  privateChannel: "Private channel",
  channelGranteesLegend: "Who can read and write",
  channelGranteesLoading: "Loading members and roles…",
  channelGranteesEmpty: "There are no roles or other members to pick yet.",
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
    "Private: only these grants, the owner and Admins can read this channel.",
  channelAccessOpenNote: "Every member can read this channel.",
  revokeAccess: "Remove",
  revokeAccessLabel: (name: string) => `Remove access for ${name}`,
  revokeAccessTitle: (name: string) => `Remove access for ${name}?`,
  revokeAccessDetail:
    "They stop reading this channel unless another grant, a role, or being the owner or an Admin still lets them.",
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
  editAccessRegrantFailed: (message: string) =>
    `The old rule was removed, but the new one was not added. ${message} Save again to add it.`,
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
  attachFilesNotAllowed: "You can't attach files in this channel.",

  copyLink: "Copy link",
  copied: "Copied",
  copyFailed: "Couldn't copy to the clipboard.",

  joinWithLink: "Join with a code or link",
  joinWithLinkTitle: "Join a Space",
  joinPreviewInviteOnly: "This Space requires a personal invitation.",
  spaceFull: "This Space is full",
  joinLinkRequired: "Enter an invite code or paste a link.",
  joinDisplayNameLabel: "Name for the owner",
  joinDisplayNameHint: "Shown only if joining needs the owner's approval.",
  joinNoteLabel: "Note to the owner",
  joinNoteTooLong: "This note is too long.",
  joinHistoryLabel: "History",
  joinHistoryLast7Days: "Last 7 days",
  joinHistoryLast30Days: "Last 30 days",
  joinHistoryAll: "All",
  join: "Join",
  joining: "Joining…",
  joinRequestPending: "Your request was sent. When it is approved, press Check approval to join.",
  joinCheckApproval: "Check approval",
  joinStillWaiting: "Still waiting for approval.",
  close: "Close",

  // Join policy, join link and requests (S7b2c, brief item 3, owner decision 23).
  spaceSettings: "Space settings",
  mirrorOnDevice: "Mirror on this device",
  mirrorBadge: "Mirror",
  mirrorBadgeHelp: "Keeps this Space's history and files available.",
  mirrorEnable: "Enable mirror",
  mirrorHelp: "Keeps this Space's full history and files on this device and shares them with members. Yappers must stay running; closing the window keeps it in the tray.",
  mirrorNotSaved: "The mirror setting isn't saved. It may reset after restarting. Please try again.",
  settingsPanelTitle: "Space settings",
  updateToManage: "Update to manage this Space",
  joinPolicyHeading: "Who can join",
  joinPolicyLoading: "Loading join policy…",
  joinPolicyLabel: (policy: "invite_only" | "approval" | "open"): string => {
    switch (policy) {
      case "invite_only":
        return "Invite only";
      case "approval":
        return "Anyone with a link, with approval";
      case "open":
        return "Anyone with a link";
    }
  },
  joinLinkCreate: "Create join link",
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
  historyPolicyLabel: "New members see earlier messages",
  historyPolicyHint: "Off, new members see only messages sent after they join or are added.",

  joinRequestsLoading: "Loading requests…",
  joinRequestsErrorTitle: "Requests unavailable",
  joinRequestsEmpty: "No pending requests.",
  joinRequestUnnamed: "Someone",
  approveRequest: "Approve",
  denyRequest: "Deny",

  // Space avatar (S7b2c, brief item 4, owner decision 22).
  spaceAvatarLabel: (name: string) => `${name} icon`,
  setAvatar: "Set icon",
  removeAvatar: "Remove icon",

  // Categories and channel ordering (S7b2c, brief item 5).
  manageCategories: "Manage categories",
  manageCategoriesTitle: "Manage categories",
  newCategoryNameLabel: "New category name",
  categoryNameRequired: "Enter a category name.",
  createCategory: "Create category",
  categoriesEmpty: "No categories yet.",
  categoryChannelCount: (count: number) => (count === 1 ? "1 channel" : `${count} channels`),
  renameCategoryLabel: (name: string) => `Rename ${name}`,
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
  spaceMenu: (name: string) => `${name} menu`,
  changeBackdrop: "Change backdrop…",
  backdropTitle: (name: string) => `Backdrop for ${name}`,
  backdropDescription: "Only on this device. Other members keep their own view.",
  backdropLegend: "Backdrop",
  backdropSave: "Save backdrop",
  optional: "Optional",
  channelActions: (channelName: string) => `Actions for #${channelName}`,
  moveFailed: (channelName: string) => `Couldn't move #${channelName}`,
  privateLabel: "Private",
  readOnlyLabel: "Read only",
  timelineDegradedTitle: "Couldn't refresh this channel",
  channelStartLine: "This is the start of the channel.",
  channelE2eeNote: "End-to-end encrypted; history lives on members' devices.",
  authorYou: "You",
  today: "Today",
  yesterday: "Yesterday",
  jumpToNewest: (count: number) =>
    count === 0 ? "Jump to newest" : count === 1 ? "1 new message" : `${count} new messages`,
  newMessagesDivider: "New messages",
  newMessagesAnnouncement: (count: number) => (count === 1 ? "1 new message" : `${count} new messages`),
  olderFailed: "Couldn't load older messages.",
  newerFailed: "Couldn't load newer messages.",
  messageActions: "Message actions",
  copyText: "Copy text",
  deleteMessageTitle: "Delete this message?",
  deleteMessageDetail: (channelName: string) =>
    `It will be removed for everyone in #${channelName} as their devices receive the deletion.`,
  deleteFailed: "Couldn't delete the message",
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
  pinnedErrorTitle: "Couldn't load pinned messages",
  pinnedEmpty: "No pinned messages in this channel yet.",
  messageSentDescription: "On this device; no device of another person holds it yet",
  messageDeliveredDescription: "Delivered to a device of another person",
  counter: (value: string, max: string) => `${value} / ${max}`,
  sendFailed: (reason: string) => `Couldn't send. ${reason}`,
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
  enterToSend: "Enter to send",
  searchClear: "Clear search",
  searchResultsTitle: (channelName: string) => `Results in #${channelName}`,
  searchResultCount: (count: number) => (count === 1 ? "1 result" : `${count} results`),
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
  emptyChannelText: "This is the start of the channel. Everything here syncs straight between members' devices.",
  emptyChannelCaption: "No messages yet. Say hello.",
  attachmentSavedOffline: "Saved offline",

  // Encryption statements, where the concepts draw them (owner decision D2, flipped 2026-09-26).
  e2eeStatement: "End-to-end encrypted",
  e2eeAbbreviation: "E2EE",
  e2eeShort: "Encrypted",
  channelE2eeTooltip: "Messages in this channel are end-to-end encrypted",
  composerE2eeTooltip: "Messages are end-to-end encrypted and stored on your devices first",
  composerE2eeBandDetail: "delivered peer to peer",

  errorMessage: (code: string | null): string => {
    const platformVaultError = code === null ? null : platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    const shortCodeError = code === null ? null : shortCodeErrorMessage(code);
    if (shortCodeError !== null) return shortCodeError;
    switch (code) {
      case "scoped_invalid_input":
        return "That input isn't valid.";
      case "scoped_not_member":
        return "You are not a member of this Space.";
      case "scoped_no_channel_access":
        return "You do not have access to this channel.";
      case "scoped_not_found":
        return "That Space or channel could not be found.";
      case "scoped_rejected":
        return "The Space rejected this action.";
      case "scoped_space_full":
        return "This Space is full";
      case "scoped_space_limit_reached":
        return "Space limit reached (200). Leave a Space to join another.";
      case "scoped_action_changed":
        return "Things changed while this action was being prepared. Try again.";
      case "scoped_network_unavailable":
        return "The network is unavailable right now.";
      case "attachment_fetch_intent_changed":
        return "This file's details changed. Try the download again.";
      case "attachment_automatic_download_limit":
        return "Choose Download to get this file; it is too large for automatic downloads.";
      case "scoped_attachment_content_unavailable":
        return "File downloads are unavailable on this device right now.";
      case "scoped_attachment_no_connected_peer":
        return "This file is unavailable from connected Space members right now.";
      case "scoped_attachment_peers_refused":
        return "Space members could not provide this file right now.";
      case "scoped_attachment_transfers_failed":
        return "The file download was interrupted.";
      // A dial the other side refused: its build lacks the protocol (P-FORWARD-COMPAT D7).
      case "peer_needs_update":
        return "The other side needs to update Yappers for this.";
      case "scoped_storage_unavailable":
      case "pending_send_storage_failed":
        return "Local storage is unavailable on this device right now.";
      case "pending_sends_full":
        return "Too many messages are waiting to send. Send or discard some first.";
      case "scoped_audio_unavailable":
        return "This device's microphones and speakers can't be listed right now. Check that one is connected, then try again.";
      case "scoped_word_filter_blocked":
        return "This Space's word filter blocks that message. Change the words and send it again.";
      case "scoped_change_too_large":
        return "This change affects too many members for now. It will be possible after an update.";
      case "nothing_to_cut":
        return "Nothing to cut.";
      case "scoped_update_required":
        return "Update Yappers to manage this Space.";
      case "scoped_send_paced":
        return "You are sending messages too fast. Wait a moment.";
      case "scoped_newcomer_probation":
        return "New members can't send links, files or more than 3 mentions in their first day.";
      case "scoped_voice_call_full":
        return "This call is full (75 people).";
      case "scoped_voice_call_full_capacity":
        return "This call is full: its members' connections can't carry more people.";
      case "scoped_voice_call_needs_update":
        return "Someone in this call needs to update Yappers before more people can join.";
      case "scoped_internal":
        return "Something went wrong on this device.";
      // A leave or a deletion that could not end the call this device holds in the Space first.
      case "call_not_ended":
        return "The current call didn't end. Try again.";
      case "scoped_avatar_invalid_type":
        return "Choose a PNG or JPEG image.";
      case "scoped_avatar_empty":
        return "That image file is empty.";
      case "scoped_avatar_too_large":
        return "That image is too large (maximum 512 KiB).";
      // Legacy picker/selection codes reused by the scoped composer's own
      // attach/remove/discard actions (see this file's own top-of-module
      // doc for exactly which calls can return each one).
      case "space_attachment_selection_invalid":
        return "The selected attachment set is empty or no longer valid.";
      case "space_attachment_selection_expired":
        return "Selected attachments expired. Choose them again.";
      case "space_attachment_selection_in_use":
        return "This attachment selection is already being sent.";
      case "space_attachment_selection_capacity":
        return "Too many attachment selections are in progress. Try again in a moment.";
      case "space_attachment_picker_unavailable":
        return "The file picker is unavailable right now.";
      case "space_attachment_source_unavailable":
        return "One of those isn't a readable file: it may have moved, or it is a folder.";
      // Pasted and dropped files join the same tray (test round 1, wave 4, the composer lane).
      case "space_attachment_selection_full":
        return "A message can carry up to 8 files.";
      case "space_attachment_paste_too_large":
        return "That is too large to paste. Attach it with the paperclip, or drop it in.";
      case "space_attachment_paste_invalid":
        return "There was nothing to paste.";
      case "space_attachment_staging_unavailable":
        return "This device couldn't keep a copy of the pasted file. Check the free space, then try again.";
      case "space_authority_unavailable":
        return "Your account is not ready yet. Try again in a moment.";
      case "state_unavailable":
        return "This device's local state is temporarily unavailable.";
      case "backend_unavailable":
        return "The backend is temporarily unavailable.";
      case "device_unlock_failed":
        return "Your device could not be unlocked. Try again.";
      // A DM call holds this device's one call slot (`docs/design/dm-calls.md`).
      case "already_in_call":
        return "You're already in a call. End it first.";
      default:
        return "Something went wrong.";
    }
  },
} as const;
