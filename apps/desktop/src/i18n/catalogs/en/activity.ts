import type {
  ActivityItemSnapshot,
  AppSnapshot,
  ContentProviderActivitySnapshot,
  DeliveryActionResponse,
} from "../../../bridge/backend";

export const activityMessages = {
  title: "Network activity",
  recentPackets: (count: number) => `Latest ${count} packets`,
  showAll: "Show all activity",
  allActivity: "All network activity",
  filters: "Activity filters",
  directionFilter: "Direction",
  kindFilter: "Kind",
  stateFilter: "State",
  filterAll: "All",
  filterIncoming: "Incoming",
  filterOutgoing: "Outgoing",
  filterDelivery: "Delivery",
  filterFriendControl: "Friend control",
  needsAttention: "Needs attention",
  clearFilters: "Clear filters",
  noFilterMatches: "No loaded records match these filters.",
  pageNumber: (page: number) => `Page ${page}`,
  closeActivity: "Close activity",
  help: "About Network Activity",
  previous: "Previous",
  next: "Next",
  empty: "No activity yet.",
  detailsTitle: "Packet detail",
  technicalDetails: "Technical details",
  openDetails: (peerName: string) => `Open details for ${peerName}`,
  retry: "Retry",
  cancelDelivery: "Cancel delivery",
  confirmCancel: "Cancel this delivery?",
  confirmCancelDescription: (peerName: string) => `It won't be sent to ${peerName}.`,
  keep: "Keep",
  retryPending: "Retry request pending.",
  retryResult: (delivered: number, deferred: number) => {
    if (delivered > 0) {
      return `Retry requested. ${delivered} verified delivery result${
        delivered === 1 ? "" : "s"
      } recorded.`;
    }
    if (deferred > 0) {
      return "Retry requested. Delivery remains pending.";
    }
    return "Retry requested. Awaiting activity verification.";
  },
  cancelResult: (
    state: DeliveryActionResponse["state"],
    mailboxDelete: DeliveryActionResponse["mailboxDelete"],
  ) => {
    const local =
      state === "cancelled"
        ? "Local retries cancelled."
        : "Cancellation requested; local result is not yet confirmed.";
    switch (mailboxDelete) {
      case "not_queued":
        return `${local} No mailbox copy was queued.`;
      case "deleted":
        return `${local} Queued mailbox copy deleted.`;
      case "failed":
        return `${local} The mailbox copy could not be deleted; the peer may still receive it.`;
      case null:
        return local;
    }
  },
  actionError: (code: string) => {
    switch (code) {
      case "delivery_not_retryable":
        return "This delivery can no longer be retried.";
      case "delivery_action_failed":
        return "Delivery action could not be completed.";
      case "backend_unavailable":
        return "Delivery controls are temporarily unavailable.";
      default:
        return `Delivery action failed. Diagnostic code: ${code}`;
    }
  },
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "unconfigured":
        return "Network is not configured";
      case "waiting_for_account":
        return "Waiting for account";
      case "starting":
        return "Starting local network";
      case "ready":
        return "Local network service is running";
      case "error":
        return "Local network service needs attention";
      case "stopped":
        return "Local network service stopped";
    }
  },
  packetId: "Packet ID",
  deliveryId: "Delivery ID",
  contentType: "Content type",
  size: "Size",
  localRecordDevice: "Local record device",
  attempt: "Attempt",
  lastAttempt: "Last attempt",
  nextAttempt: "Next attempt",
  terminalTime: "Terminal time",
  outgoingContent: "Outgoing content",
  direction: (direction: ActivityItemSnapshot["direction"]) =>
    direction === "incoming" ? "Incoming" : "Outgoing",
  /** In human words, never the raw packet kind (`contentType` sits in the details panel instead). */
  packetKind: (kind: ActivityItemSnapshot["packetKind"]): string => {
    switch (kind) {
      case "generic":
        return "Direct message";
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
