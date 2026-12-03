import { commandErrorMessage } from "../../commandErrors";
// Catalog for Settings > About's diagnostics (X1): the build, the network and the
// sync state as Hub can read them, and Copy diagnostics. The copied report
// itself is English in every interface language (features/settings/
// diagnosticsModel.ts): it is for whoever reads a bug report.

import type { RelayConnection } from "../../../features/settings/diagnosticsModel";

export const diagnosticsMessages = {
  title: "Diagnostics",
  description:
    "For bug reports. No keys or message text are included.",
  loading: "Reading diagnostics...",
  refresh: "Refresh diagnostics",
  reportLabel: "Report",
  reportHint: "Everything below as plain text, to paste into a bug report.",
  copy: "Copy diagnostics",
  copied: "Diagnostics copied",
  copyFailed: "Couldn't copy the diagnostics.",
  logsLabel: "Logs",
  logsHint:
    "Recent logs in a file you choose. Secrets and messages are left out.",
  saveLogs: "Save logs",
  /** Phones: the same logs go out through the system share sheet (#58). */
  shareLogs: "Share logs",
  shareLogsHint:
    "Recent logs via the share menu. Secrets and messages are left out.",
  logsSaved: (destination: string) => `Logs saved to ${destination}`,
  saveLogsFailed: (code: string): string => commandErrorMessage("en", code, "diagnostics.saveLogsFailed"),
  unavailableLabel: "Couldn't be read",
  buildTitle: "This build",
  version: "Version",
  build: "Build",
  buildValue: (commit: string, profile: string, dirty: boolean) =>
    `${commit} · ${profile}${dirty ? " · local changes" : ""}`,
  frontend: "Frontend",
  networkTitle: "Network",
  relays: "Relays",
  relaysDefault: "Default relays",
  relaysCustom: "Your own relays",
  homeRelay: "Home relay",
  homeRelayNone: "Not reported",
  relayConnection: "Relay connection",
  connection: (state: RelayConnection): string => {
    switch (state) {
      case "connected":
        return "Connected";
      case "connecting":
        return "Connecting";
      case "fell_back":
        return "Your relay isn't answering; using defaults";
      case "off":
        return "Off while the network isn't running";
      case "not_reported":
        return "Not reported";
    }
  },
  livePaths: "Live paths",
  paths: (direct: number, relayed: number, unknown: number) =>
    `${direct} direct, ${relayed} relayed${unknown > 0 ? `, ${unknown} unknown` : ""}`,
  pathsNote: (spaces: number, unread: number) =>
    `Counted per Space and person, over ${spaces === 1 ? "1 Space" : `${spaces} Spaces`}` +
    `${unread > 0 ? `; ${unread} couldn't be read` : ""}.`,
  unresolvedRoutes: "Routes without an address",
  networkProblem: "Network problem",
  attachmentTransfersTitle: "File transfers",
  attachmentTransferBytes: "Bytes",
  attachmentTransferTime: "Time",
  attachmentTransferRanges: "Ranges",
  attachmentTransferHolders: "Holders",
  attachmentTransferTransport: "Transport",
  attachmentTransferRetries: "Retries",
  attachmentTransferStalls: "Stalls",
  attachmentTransferRtt: "Min RTT",
  attachmentTransferMs: (value: string) => `${value} ms`,
  attachmentTransferNone: "–",
  attachmentTransport: {
    direct: "Direct",
    relay: "Relay",
    mixed: "Mixed",
    unknown: "Unknown",
  },
  syncTitle: "Sync",
  syncNever: "Hasn't run yet",
  syncLast: "Last account sync",
  syncTrigger: (trigger: string): string => {
    switch (trigger) {
      case "startup":
        return "At startup";
      case "account_mutation":
        return "After an account change";
      case "interval":
        return "On schedule";
      case "route_upsert":
        return "After a route change";
      case "recovery_coalesced":
        return "After recovering";
      case "sibling_ahead":
        return "When another device had news";
      default:
        return "Other change";
    }
  },
  syncRoutes: "Devices reached",
  syncRoutesValue: (considered: number, succeeded: number, deferred: number, failed: number) =>
    `${succeeded} of ${considered} succeeded, ${deferred} deferred, ${failed} failed`,
  syncDocuments: "Documents processed",
  syncFailures: "Failures",
  syncFailuresNone: "None",
  syncLastFailure: "Last device sync failure",
  syncSkippedContacts: "Contacts skipped",
  syncLastGovernanceFailure: "Last Space settings sync failure",
  // The app's health (R-STORE-8): the diagnostics group and the shell's notice.
  healthTitle: "Health",
  healthData: "Local data",
  healthDataValue: (damaged: number, repaired: number, checking: boolean): string => {
    const running = checking ? "; checks still running" : "";
    if (damaged === 0 && repaired === 0) return `No problems found${running}`;
    return `${damaged} damaged, ${repaired} repaired${running}`;
  },
  healthStorage: "Storage",
  healthStorageFull: "Full",
  healthStorageOk: "Within its limit",
  healthStopped: "Stopped services",
  healthStoppedNone: "None",
  unavailableValue: "Try refreshing",
  networkFailed: "Connection failed",
  syncFailed: "Sync failed",
  serviceUnknown: "Background service",
  services: {
    content_provider_lifecycle: "File availability",
    protocol_server: "Connections",
    mailbox_poll: "Message checks",
    account_restore_service: "Account recovery",
    account_recovery_discovery: "Recovery search",
    scoped_room_sessions: "Space connections",
    profile_publication: "Profile updates",
    profile_photos: "Profile photos",
    backup_buddies: "Backup friends",
    dm_history: "Message history",
    cached_mirrors: "Saved Spaces",
    attachment_retries: "File downloads",
    account_sync: "Device sync",
    route_publication: "Device discovery",
    manifest_refresh: "Account updates",
    delivery_retry: "Message delivery",
    relationship_publication: "Friend updates",
    friend_resync: "Friend sync",
    relay_fallback: "Connection recovery",
  },
  healthNoticeDamagedTitle: "Some local data is damaged",
  healthNoticeDamaged:
    "Parts of Yappers may not work. Restoring from recovery words fixes it.",
  healthNoticeFullTitle: "Storage is full",
  healthNoticeFull: "Free some space so new files can be kept.",
  healthNoticeStoppedTitle: "A background service stopped",
  healthNoticeStopped: "Messages may arrive late until Yappers restarts.",
} as const;
