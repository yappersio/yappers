import type { ContactSnapshot } from "../../../bridge/backend";

export const peopleMessages = {
  title: "Friends",
  connectionCount: (count: number) => `${count} connections`,
  addFriend: "Add friend",
  friendCode: "Friend code",
  yourFriendCode: "Your friend code",
  preparingFriendCode: "Preparing",
  republishFriendCode: "Prepare friend code again",
  pending: "Pending",
  accept: "Accept",
  ignore: "Ignore",
  block: "Block",
  friends: "Friends",
  noFriends: "You have no friends yet.",
  sendMessage: "Send message",
  restricted: "Restricted",
  message: "Message",
  send: "Send",
  sendRequest: "Send request",
  defaultDisplayName: "Hub user",
  contactState: (state: ContactSnapshot["state"]): string => {
    switch (state) {
      case "pending":
        return "Pending";
      case "accepted":
        return "Connected";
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
      case "packet_network_unavailable":
        return "Connection is not ready.";
      case "friend_code_publication_failed":
        return "Friend code could not be prepared.";
      case "packet_payload_too_large":
        return "Message is too large.";
      case "packet_delivery_failed":
        return "Message could not be sent.";
      case "packet_state_refresh_failed":
        return "Message was sent, but status could not be refreshed.";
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
