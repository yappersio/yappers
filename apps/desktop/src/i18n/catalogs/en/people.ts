import type { ContactSnapshot } from "../../../bridge/backend";

export const peopleMessages = {
  title: "People",
  librarySummary: (accepted: number, pending: number) =>
    `${accepted} accepted, ${pending} pending`,
  addFriend: "Add person",
  friendCode: "Friend code",
  yourFriendCode: "Your friend code",
  preparingFriendCode: "Preparing",
  republishFriendCode: "Prepare friend code again",
  search: "Search people",
  searchPrivacy: "Search stays in memory and uses only loaded profile data.",
  profileStatusMeaning: "Profile status is profile text, not live presence.",
  profileStatus: (status: string) => `Profile status: ${status}`,
  pending: "Pending",
  accepted: "Accepted",
  ignored: "Ignored",
  blocked: "Blocked",
  noPending: "No pending relationships.",
  noAccepted: "No accepted people yet.",
  noIgnored: "No ignored people.",
  noBlocked: "No blocked people.",
  noSearchResults: "No matching people in this group.",
  profileRequiredForRequest:
    "Set an account profile before sending a friend request.",
  sendRequest: "Send request",
  contactState: (state: ContactSnapshot["state"]): string => {
    switch (state) {
      case "pending":
        return "Pending";
      case "accepted":
        return "Accepted";
      case "ignored":
        return "Ignored";
      case "blocked":
        return "Blocked";
    }
  },
  error: (code: string): string => {
    switch (code) {
      case "invalid_friend_code":
        return "Friend code is invalid.";
      case "friend_network_unavailable":
        return "Connection is not ready.";
      case "friend_code_publication_failed":
        return "Friend code could not be prepared.";
      case "profile_required_for_friend_request":
        return "Set an account profile before sending a request.";
      case "display_name_too_long":
        return "Display name is too long.";
      case "invalid_display_name":
        return "Display name cannot be empty.";
      case "profile_text_too_long":
        return "Profile text is too long.";
      case "profile_update_failed":
        return "Profile could not be saved.";
      case "profile_refresh_pending":
        return "Profile was saved. The view is refreshing.";
      default:
        return "Action could not be completed.";
    }
  },
} as const;
