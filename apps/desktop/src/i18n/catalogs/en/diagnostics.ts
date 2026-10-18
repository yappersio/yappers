import { commandErrorMessage } from "../../commandErrors";
// Catalog for Settings > About's diagnostics (X1): the build, the network and the
// sync state as Hub can read them, and Copy diagnostics. The copied report
// itself is English in every interface language (features/settings/
// diagnosticsModel.ts): it is for whoever reads a bug report.

import type { RelayConnection } from "../../../features/settings/diagnosticsModel";

export const diagnosticsMessages = {
  title: "Diagnostics",
  description:
    "What a bug report needs: this build, your relays and paths, and how syncing is going. Ids are cut to eight characters, and no keys or message text are included.",
  loading: "Reading diagnostics...",
  refresh: "Refresh diagnostics",
  reportLabel: "Report",
  reportHint: "Everything below as plain text, to paste into a bug report.",
  copy: "Copy diagnostics",
  copied: "Diagnostics copied",
  copyFailed: "Couldn't copy the diagnostics.",
  logsLabel: "Logs",
  logsHint:
    "The recent logs, with this report at the top, in a file you choose. Keys, tokens, passwords and links are cut out; message text and recovery words are never logged.",
  saveLogs: "Save logs",
  /** Phones: the same logs go out through the system share sheet (#58). */
  shareLogs: "Share logs",
  shareLogsHint:
    "The recent logs, with this report at the top, through the share menu. Keys, tokens, passwords and links are cut out; message text and recovery words are never logged.",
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
        return "Your relay isn't answering, so the default relays are in use";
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
        return trigger;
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
  syncLastGovernanceFailure: "Last peer governance failure",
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
  healthNoticeDamagedTitle: "Some local data is damaged",
  healthNoticeDamaged:
    "Parts of Yappers may not work. Restoring your account from its recovery words fixes it.",
  healthNoticeFullTitle: "Storage is full",
  healthNoticeFull: "Free some space so new files can be kept.",
  healthNoticeStoppedTitle: "A background service stopped",
  healthNoticeStopped: "Messages may arrive late until Yappers restarts.",
} as const;
