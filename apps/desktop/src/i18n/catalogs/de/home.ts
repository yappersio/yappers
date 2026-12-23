import { commandErrorMessage } from "../../commandErrors";
import type { ActivityItemSnapshot, AppSnapshot } from "../../../bridge/backend";

export const homeMessages = {
  title: "Start",
  contextTitle: "Netzwerk",
  spacesSectionTitle: "Spaces",
  peopleSectionTitle: "Personen",
  showAllSpaces: "Alle Spaces anzeigen",
  showAllPeople: "Alle Personen anzeigen",
  noSpacesYet: "Noch keine Spaces.",
  noPeopleYet: "Noch keine Personen.",
  spaceUnreadCount: (count: number) => `${count} ungelesen`,
  setUpProfileTitle: "Profil einrichten",
  /** The greeting before the display name ("Good evening, Deniz"); the name follows it. */
  greetingLead: (period: "morning" | "afternoon" | "evening" | "night"): string => {
    switch (period) {
      case "morning":
        return "Guten Morgen,";
      case "afternoon":
        return "Guten Tag,";
      case "evening":
        return "Guten Abend,";
      case "night":
        return "Gute Nacht,";
    }
  },
  devicesTitle: "Deine Geräte",
  allDevices: "Alle Geräte",
  voicePeople: "Im Raum",
  voicePeopleMore: (count: number) => `+${count}`,
  voiceGoToRoom: "Zum Raum",
  /** The unread Spaces under the attention items (decision 2026-09-29). */
  unreadSpacesTitle: "Ungelesen in Spaces",
  unreadSpacesAll: "Alle anzeigen",
  unreadSpacesMoreChannels: (count: number) => `+${count}`,
  unreadMentionsLabel: (count: string) => {
    const plural = new Intl.PluralRules("de-DE").select(Number(count));
    return `${count} ${plural === "one" ? "ungelesene Erwähnung" : "ungelesene Erwähnungen"}`;
  },
  unreadMentionsPartial: "Einige Erwähnungen fehlen möglicherweise",
  unreadSpaceLabel: (space: string, count: string, channel: string) =>
    `${space}: ${count} ungelesen. Öffne #${channel}`,
  moreDevices: (count: number) => `+${count} weitere`,
  recentActivityTitle: "Letzte Aktivität",
  recentActivityLoading: "Letzte Aktivität wird geladen…",
  recentActivityEmpty: "Keine letzte Aktivität.",
  recentActivityFailed: (_code: string) => commandErrorMessage("de", _code, "home.recentActivityFailed"),
  activityState: (state: ActivityItemSnapshot["state"]): string => {
    switch (state) {
      case "sent":
        return "Gesendet";
      case "pending":
        return "Ausstehend";
      case "retrying":
        return "Neuer Versuch";
      case "received":
        return "Empfangen";
      case "failed":
        return "Fehlgeschlagen";
      case "expired":
        return "Abgelaufen";
      case "unavailable":
        return "Nicht verfügbar";
      case "ignored":
        return "Ignoriert";
      case "blocked":
        return "Blockiert";
    }
  },
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "ready":
        return "Netzwerk läuft";
      case "starting":
        return "Netzwerk startet";
      case "waiting_for_account":
        return "Warten auf ein Konto";
      case "unconfigured":
        return "Netzwerk nicht eingerichtet";
      case "error":
        return "Netzwerkfehler";
      case "stopped":
        return "Netzwerk gestoppt";
    }
  },
  attention: "Braucht Aufmerksamkeit",
  recentTitle: "Zuletzt",
  recentNew: "Neu",
  recentShowInChat: "Im Chat anzeigen",
  requestsTitle: "Freundschaftsanfragen",
  requestsAll: (count: number) => `Alle (${count})`,
  settingsAction: "Einstellungen",
  viewActivityAction: "Aktivität anzeigen",
  retryAction: "Erneut versuchen",
  contentStorageDegraded: "Der Speicher braucht Aufmerksamkeit.",
  contentStorageDegradedDetail: "Schaffe Platz oder ändere die Limits in den Einstellungen.",
  refreshFailed: (_code: string) =>
    commandErrorMessage("de", _code, "home.refreshFailed"),
  refreshFailedDetail: "Einige Informationen hier sind möglicherweise veraltet, bis das gelingt.",
} as const;
