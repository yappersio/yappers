import type { ActivityItemSnapshot, AppSnapshot } from "../../../bridge/backend";

export const homeMessages = {
  title: "Home",
  contextTitle: "Network",
  spacesSectionTitle: "Spaces",
  peopleSectionTitle: "People",
  showAllSpaces: "Show all Spaces",
  showAllPeople: "Show all people",
  noSpacesYet: "No Spaces yet.",
  noPeopleYet: "No people yet.",
  syncingSpaceName: "Syncing Space",
  syncingSpaceConnecting: "Syncing…",
  syncingSpaceNoPeer: "Waiting for a member to be reachable",
  spaceUnreadCount: (count: number) => `${count} unread`,
  setUpProfileTitle: "Set up your profile",
  /** The greeting before the display name ("Good evening, Deniz"); the name follows it. */
  greetingLead: (period: "morning" | "afternoon" | "evening" | "night"): string => {
    switch (period) {
      case "morning":
        return "Good morning,";
      case "afternoon":
        return "Good afternoon,";
      case "evening":
        return "Good evening,";
      case "night":
        return "Good night,";
    }
  },
  devicesTitle: "Your devices",
  devicesCount: (count: number) => `${count} ${count === 1 ? "device" : "devices"}`,
  pairDeviceHint: "Use Hub on another computer too: pair it with this one.",
  allDevices: "All devices",
  voicePeople: "In the room",
  voicePeopleMore: (count: number) => `+${count}`,
  voiceGoToRoom: "Go to room",
  /** The unread Spaces under the attention items (owner 2026-09-29). */
  unreadSpacesTitle: "Unread in Spaces",
  unreadSpacesAll: "See all",
  unreadSpacesMoreChannels: (count: number) => `+${count}`,
  unreadSpaceLabel: (space: string, count: string, channel: string) =>
    `${space}: ${count} unread. Open #${channel}`,
  openDeviceDetails: (name: string, generation: number) =>
    `Open details for ${name}, generation ${generation}`,
  moreDevices: (count: number) => `+${count} more`,
  recentActivityTitle: "Recent activity",
  recentActivityLoading: "Loading recent activity…",
  recentActivityEmpty: "No recent activity.",
  recentActivityFailed: (code: string) => `Recent activity could not load. Diagnostic code: ${code}`,
  activityState: (state: ActivityItemSnapshot["state"]): string => {
    switch (state) {
      case "sent":
        return "Sent";
      case "pending":
        return "Pending";
      case "retrying":
        return "Retrying";
      case "received":
        return "Received";
      case "failed":
        return "Failed";
      case "expired":
        return "Expired";
      case "unavailable":
        return "Unavailable";
      case "ignored":
        return "Ignored";
      case "blocked":
        return "Blocked";
    }
  },
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "ready":
        return "Network runtime is running";
      case "starting":
        return "Network runtime is starting";
      case "waiting_for_account":
        return "Network runtime is waiting for an account";
      case "unconfigured":
        return "Network runtime is not configured";
      case "error":
        return "Network runtime reported an error";
      case "stopped":
        return "Network runtime is stopped";
    }
  },
  networkMeaning:
    "Runtime state does not prove peer availability or delivery completion.",
  attention: "Needs attention",
  attentionEmpty: "Nothing needs you.",
  reviewAction: "Review",
  settingsAction: "Settings",
  viewActivityAction: "View activity",
  retryAction: "Retry",
  pendingRelationships: (count: string) =>
    `${count} pending relationship record${count === "1" ? "" : "s"}`,
  pendingRelationshipsDetail: "Accept or ignore them in People.",
  contentStorageDegraded: "Content storage needs maintenance.",
  contentStorageDegradedDetail: "Free up space or change limits in Settings.",
  refreshFailed: (code: string) =>
    `Canonical state refresh failed. Diagnostic code: ${code}`,
  refreshFailedDetail: "Some information here may be out of date until this succeeds.",
} as const;
