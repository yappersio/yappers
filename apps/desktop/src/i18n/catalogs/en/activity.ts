import type {
  ActivityItemSnapshot,
  ContentProviderActivitySnapshot,
} from "../../../bridge/backend";

export const activityMessages = {
  title: "Network activity",
  recentPackets: (count: number) => `Latest ${count} packets`,
  showAll: "Show all activity",
  allActivity: "All network activity",
  closeActivity: "Close activity",
  help: "About Network Activity",
  closeHistory: "Close activity history",
  pageSummary: (page: number, limit: number) => `Page ${page} · Up to ${limit} records`,
  previous: "Previous",
  next: "Next",
  empty: "No activity yet.",
  providerTitle: "Content transfers",
  retry: "Retry",
  cancelDelivery: "Cancel delivery",
  confirmCancel: "Cancel this delivery?",
  remoteCopyDeleteFailed:
    "Delivery was cancelled locally. The remote copy could not be deleted; the peer may still receive it.",
  packetId: "Packet ID",
  deliveryId: "Delivery ID",
  localRecordDevice: "Local record device",
  attempt: "Attempt",
  lastAttempt: "Last attempt",
  nextAttempt: "Next attempt",
  outgoingContent: "Outgoing content",
  direction: (direction: ActivityItemSnapshot["direction"]) =>
    direction === "incoming" ? "Incoming" : "Outgoing",
  packetKind: (kind: ActivityItemSnapshot["packetKind"]): string => {
    switch (kind) {
      case "generic":
        return "Packet";
      case "friend_request":
        return "Friend request";
      case "friend_decision":
        return "Friend decision";
    }
  },
  state: (state: ActivityItemSnapshot["state"]): string => {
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
  providerOutcome: (outcome: ContentProviderActivitySnapshot["outcome"]): string => {
    switch (outcome) {
      case "accepted":
        return "Sent";
      case "connected":
        return "Connected";
      case "rejected":
        return "Rejected";
      case "rate_limited":
        return "Rate limited";
      case "timed_out":
        return "Timed out";
      case "retry_scheduled":
        return "Retry scheduled";
      case "transport_error":
        return "Connection error";
      case "malformed":
      case "invalid_signature":
        return "Invalid request";
    }
  },
  error: (code: string): string => {
    switch (code) {
      case "store_unavailable":
        return "Local records could not be read.";
      case "account_not_ready":
        return "Account is not ready.";
      case "delivery_not_retryable":
        return "This delivery can no longer be retried.";
      case "delivery_action_failed":
        return "Delivery action could not be completed.";
      default:
        return "Activity could not be loaded.";
    }
  },
} as const;
