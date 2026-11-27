// The Create Space and Create channel forms (test round 1, T15 and F): what
// they add to the shared Spaces words in `scopedSpaces` -- the admission
// cards, the Space icon, the category and the private switch, and what they
// say when a step after the creation fails. Titles, name fields and the error
// sentences stay in `scopedSpaces`.

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const createFormsMessages = {
  nameTooLong: "Dieser Name ist zu lang.",
  tryAgain: "Erneut versuchen",
  skip: "Überspringen",

  // Create Space: who can join, chosen at creation.
  admissionLegend: "Wer beitreten kann",
  admissionLabel: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Nur mit Einladung";
      case "approval":
        return "Genehmigung";
      case "open":
        return "Offen";
    }
  },
  admissionDescription: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Nur Personen mit einer Einladung können beitreten.";
      case "approval":
        return "Mitglieder genehmigen Beitrittsanfragen.";
      case "open":
        return "Jeder mit dem Link kann beitreten.";
    }
  },
  admissionSaveFailed: (reason: string) =>
    `Diese Wahl wurde nicht gespeichert. ${reason} Versuche es erneut oder ändere sie in den Einstellungen des Space.`,

  // Create Space: the optional icon.
  iconLabel: "Space-Symbol",
  iconHint: "PNG oder JPEG, bis 512 KB. Alle im Space sehen es.",
  iconChoose: "Bild auswählen",
  iconChange: "Bild ändern",
  iconRemove: "Bild entfernen",
  iconSaveFailed: (reason: string) =>
    `Das Symbol wurde nicht gespeichert. ${reason} Versuche es erneut oder lege es in den Einstellungen des Space fest.`,

  // A new Space's first channels, when they could not be made.
  defaultChannelsFailedTitle: "Die ersten Kanäle fehlen",
  defaultChannelsFailed: (reason: string) => `${reason} Füge Kanäle über die Kanalliste hinzu.`,

  // Create channel: the category and the private switch.
  categoryLabel: "Kategorie",
  categoryNone: "Keine Kategorie",
  categoryNotSyncedNote: "Dieser Kanal übernimmt die Berechtigungen der Kategorie erst, wenn ein Manager sie anwendet.",
  channelNotSyncedToast: "Der Kanal wurde erstellt, übernahm aber nicht die Berechtigungen der Kategorie; ein Manager kann sie anwenden.",
  categorySaveFailed: (reason: string) =>
    `Erstellt, aber nicht in diese Kategorie verschoben. ${reason} Verschiebe ihn über die Liste.`,
  privateDescription:
    "Nur Mitglieder und Rollen, die du auswählst, können lesen und schreiben. Eigentümer und Admins können es immer.",

  // Create channel: the optional Channel settings section and the settings it saves after creation.
  channelSettingsTitle: "Kanaleinstellungen",
  channelSettingsHint: "Optional. Du kannst sie später ändern.",
  optional: "Optional",
  topicSaveFailed: (reason: string) =>
    `Der Kanal wurde erstellt, aber sein Thema wurde nicht gespeichert. ${reason} Lege es in den Kanaleinstellungen fest.`,
  slowModeSaveFailed: (reason: string) =>
    `Der Kanal wurde erstellt, aber sein Slow-Modus wurde nicht gespeichert. ${reason} Lege ihn in den Kanaleinstellungen fest.`,

  // Create channel: the type cards, the announcement's writers and the channel icon.
  channelKindLabel: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Textkanal";
      case "voice":
        return "Sprachkanal";
      case "announcement":
        return "Ankündigungskanal";
      case "app":
        return "App-Raum";
      case "forum":
        return "Forum";
    }
  },
  channelKindDescription: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Nachrichten und Dateien";
      case "voice":
        return "Live sprechen";
      case "announcement":
        return "Alle lesen, ausgewählte Personen schreiben";
      case "app":
        return "Eine Yapp für alle hier";
      case "forum":
        return "Beiträge zum Diskutieren";
    }
  },
  writersLegend: "Wer schreiben kann",
  writersDescription:
    "Alle lesen. Du, der Eigentümer und Admins können immer schreiben; füge unten weitere hinzu.",
  channelIconLabel: "Symbol",
  channelIconNone: "Kein Symbol",
  channelIconChoose: "Symbol auswählen",
  channelIconChange: "Symbol ändern",
  channelIconRemove: "Symbol entfernen",
  channelIconMissing: "Dieses Symbol fehlt. Wähle ein anderes oder entferne es.",
  channelIconSaving: "Symbol wird gespeichert…",
  channelIconSaveFailed: (reason: string) => `Das Symbol wurde nicht gespeichert. ${reason}`,
} as const;
