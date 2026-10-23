import { commandErrorMessage } from "../../commandErrors";
import type {
  ActivityItemSnapshot,
  ActivityDeliveryIssue,
  ActivityDeliveryReason,
  AppSnapshot,
  ContentProviderActivitySnapshot,
  DeliveryActionResponse,
  DeliveryRetryOutcome,
} from "../../../bridge/backend";

export const activityMessages = {
  title: "Network activity",
  recentPackets: (count: number) => `Latest ${count} items`,
  showAll: "Show all activity",
  allActivity: "All network activity",
  filters: "Filters",
  directionFilter: "Direction",
  kindFilter: "Kind",
  stateFilter: "State",
  filterAll: "All",
  filterIncoming: "Incoming",
  filterOutgoing: "Outgoing",
  filterDelivery: "Delivery",
  filterFriendControl: "Friend control",
  needsAttention: "Needs attention",
  clearFilters: "Clear",
  noFilterMatches: "Nothing matches these filters.",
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
  waiting: "Waiting",
  waitingGroup: (count: number, peerName: string, morePages: boolean) =>
    `${morePages ? "At least " : ""}${count} messages to ${peerName} are waiting`,
  waitingGroupScope: "Open the group to see each delivery.",
  deliveryExplanation: "Delivery status",
  deliveryReason: (reason: ActivityDeliveryReason): string => {
    switch (reason) {
      case "queued": return "Queued; not tried yet.";
      case "confirmation_pending": return "Waiting for their device to confirm.";
      case "confirmation_unverified": return "The reply did not confirm delivery.";
      case "peer_unreachable": return "Couldn't reach their device.";
      case "peer_needs_update": return "The contact needs to update Yappers for this.";
      case "local_failure": return "This attempt could not complete delivery.";
      case "delivery_stopped": return "Auto-retries stopped. Open the chat to resend.";
      case "local_receipt_missing": return "Delivery recorded, but no receipt details here.";
      case "local_delivery_missing": return "This device has no local delivery details for this record.";
      case "cancelled": return "Retries were cancelled on this device.";
      case "expired": return "The delivery's retry period ended.";
      case "none": return "No delivery reason is recorded for this item.";
    }
  },
  deliveryRecovery: (recovery: ActivityDeliveryIssue["recovery"]): string => {
    switch (recovery) {
      case "wait": return "You can wait; it keeps retrying.";
      case "retry": return "You can try again from this device.";
      case "open_conversation": return "Open the conversation to review the messages available here.";
      case "check_other_device": return "Check this chat on your other device.";
      case "none": return "There is no delivery action available here.";
    }
  },
  deliverySource: (source: ActivityDeliveryIssue["source"]): string => source === "local_state"
    ? "Based on this device's local records." : source === "current_attempt"
      ? "Reported by this manual attempt." : "This device has no verified reason details.",
  openConversation: "Open conversation",
  actionPending: "Running delivery action…",
  lastManualAction: "Last manual action",
  noManualAction: "No manual delivery action recorded in this session.",
  targetChanged: "This delivery changed. Open its latest details.",
  failureStage: "Attempt failure stage",
  /** A retry's failure stage in words; a stage this build does not know is named as it came. */
  failureStageLabel: (stage: string): string => {
    switch (stage) {
      case "route_authority": return "Checking the contact's device route";
      case "connect": return "Connecting";
      case "stream": return "Opening the stream";
      case "frame": return "Sending the data";
      case "resource": return "Local resources";
      case "timeout": return "Timed out";
      case "receipt_settlement": return "Confirming the receipt";
      default: return `Unrecognised stage (${stage})`;
    }
  },
  failureCode: "Attempt diagnostic code",
  retryOutcome: (outcome: DeliveryRetryOutcome["outcome"] | null): string => {
    switch (outcome) {
      case "delivered": return "Tried: the contact's device confirmed delivery.";
      case "still_waiting": return "Tried: still waiting for delivery confirmation.";
      case "mailbox_queued": return "Tried: a mailbox copy was queued; delivery is not yet confirmed.";
      case "not_attempted": return "No delivery attempt ran for this request.";
      case "unavailable": return "The exact result of this request is unavailable.";
      case null: return "No verified result for this delivery.";
    }
  },
  cancelDelivery: "Cancel delivery",
  confirmCancel: "Cancel this delivery?",
  confirmCancelDescription: (peerName: string) => `Stops retries to ${peerName}. A copy already received can't be recalled.`,
  keep: "Keep",
  retryPending: "Retry request pending.",
  retryResult: (delivered: number, deferred: number) => {
    if (delivered > 0) {
      return `Retried. ${delivered} ${delivered === 1 ? "delivery" : "deliveries"} confirmed.`;
    }
    if (deferred > 0) {
      return "Retried. Still pending.";
    }
    return "Retried. Waiting for confirmation.";
  },
  cancelResult: (
    state: DeliveryActionResponse["state"],
    mailboxDelete: DeliveryActionResponse["mailboxDelete"],
  ) => {
    const local =
      state === "cancelled"
        ? "Retries cancelled."
        : "Cancel requested; not confirmed yet.";
    switch (mailboxDelete) {
      case "not_queued":
        return `${local} No mailbox copy was queued.`;
      case "deleted":
        return `${local} Queued mailbox copy deleted.`;
      case "failed":
        return `${local} The mailbox copy couldn't be deleted; they may still get it.`;
      case null:
        return local;
    }
  },
  actionError: (code: string) => commandErrorMessage("en", code, "activity.actionError"),
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "unconfigured":
        return "Network not set up";
      case "waiting_for_account":
        return "Waiting for account";
      case "starting":
        return "Starting network";
      case "ready":
        return "Network is running";
      case "error":
        return "Network needs attention";
      case "stopped":
        return "Network stopped";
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
  state: (state: ActivityItemSnapshot["state"] | "waiting" | "cancelled"): string => {
    switch (state) {
      case "sent":
        return "Sent";
      case "pending":
        return "Pending";
      case "waiting":
        return "Waiting";
      case "cancelled":
        return "Cancelled";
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
  error: (code: string): string => commandErrorMessage("en", code, "activity.error"),
} as const;
