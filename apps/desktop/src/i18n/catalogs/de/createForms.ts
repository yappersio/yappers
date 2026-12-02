// The Create Space and Create channel forms (test round 1, T15 and F): what
// they add to the shared Spaces words in `scopedSpaces` -- the admission
// cards, the Space icon, the category and the private switch, and what they
// say when a step after the creation fails. Titles, name fields and the error
// sentences stay in `scopedSpaces`.

import type { DiscordMissingPart, DiscordSkipKind } from "../../../bridge/discordTemplateBridge";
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
  roomAppSetFailedTitle: "Der Raum wurde erstellt, aber seine Yapp wurde nicht festgelegt",
  roomAppSetFailedLine: "Öffne den Raum und drücke auf App festlegen, um es erneut zu versuchen.",
  roomAppInstallerOnly:
    "Nur Personen, die Apps installieren können, können hier eine Yapp wählen. Du kannst den Raum jetzt erstellen und seine Yapp später festlegen.",
  roomAppPickFirst: "Wähle eine Yapp, um diesen Raum zu erstellen.",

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

  // Import from a Discord template: its own dialog, opened from Create Space.
  discordImport: {
    entry: "Aus einer Discord-Vorlage importieren",
    title: "Aus Discord importieren",
    linkLabel: "Vorlagenlink",
    linkHint: "Füge einen discord.new- oder discord.com/template-Link ein. Nur der Aufbau kommt mit: Kanäle, Kategorien und Rollen.",
    linkInvalid: "Das ist kein Discord-Vorlagenlink.",
    preview: "Vorschau",
    back: "Zurück",
    create: "Space erstellen",
    fetching: "Vorlage wird von Discord geholt…",
    building: "Dein Space wird aufgebaut…",
    nameLabel: "Name des Space",
    channelsHeading: "Kanäle",
    rolesHeading: "Rollen",
    skippedHeading: "Kommt nicht mit",
    noRoles: "Keine Rollen außer Alle.",
    uncategorized: "Ohne Kategorie",
    private: "Privat",
    readOnly: "Nur lesen",
    privacyTitle: "Discord kontaktieren?",
    privacyBody: "Um die Vorlage zu lesen, fragt dieses Gerät sie bei discord.com an, daher sieht Discord deine IP-Adresse. Nichts über dein Konto wird gesendet.",
    privacyContinue: "Weiter",
    privacyCancel: "Abbrechen",
    doneTitle: "Dein Space ist bereit",
    doneMissing: "Ein paar Teile konnten nicht erstellt werden. Du kannst sie in den Space-Einstellungen hinzufügen.",
    openSpace: "Space öffnen",
    skipReason: (kind: DiscordSkipKind): string => {
      switch (kind) {
        case "administrator_on_everyone":
          return "Administrator bei @everyone wird nicht übernommen: Jedes Mitglied hätte sonst jede Berechtigung.";
        case "unmapped_permissions":
          return "Yappers hat keine passende Berechtigung.";
        case "member_overwrites":
          return "Einstellungen für einzelne Mitglieder verweisen auf Personen im Discord-Server.";
        case "channel_permissions":
          return "Yappers-Kanäle haben diese Berechtigungseinstellungen nicht.";
        case "role_restriction":
          return "Eine Rolle kann in einem Kanal, den alle anderen nutzen, nicht versteckt oder auf Nur-Lesen gesetzt werden.";
        case "slowmode":
          return "Der Slowmode pro Kanal kommt nicht mit.";
        case "voice_user_limit":
          return "Sprachkanäle haben hier kein Personenlimit.";
        case "age_restricted":
          return "Die Altersbeschränkung kommt nicht mit.";
        case "stage_as_voice":
          return "Stage-Kanäle kommen als Sprachkanäle mit.";
        case "unsupported_channel":
          return "Yappers hat keinen Kanal dieser Art.";
        case "afk_channel":
          return "Yappers hat keinen AFK-Kanal.";
        case "verification_level":
          return "Die Verifizierungsstufe kommt nicht mit. Lege in den Space-Einstellungen fest, wer beitreten kann.";
        case "explicit_content_filter":
          return "Der Inhaltsfilter kommt nicht mit. Die Space-Einstellungen haben einen Wortfilter.";
        case "role_icon":
          return "Rollensymbole kommen nicht mit.";
        case "server_language":
          return "Die Serversprache kommt nicht mit.";
      }
    },
    missingPart: (part: DiscordMissingPart): string => {
      switch (part) {
        case "everyone":
          return "Berechtigungen für alle";
        case "role":
          return "Rolle";
        case "category":
          return "Kategorie";
        case "category_permissions":
          return "Kategorieberechtigungen";
        case "channel":
          return "Kanal";
        case "channel_topic":
          return "Kanalthema";
        case "channel_placement":
          return "Kategorie des Kanals";
        case "channel_permissions":
          return "Kanalberechtigungen";
      }
    },
  },
} as const;
