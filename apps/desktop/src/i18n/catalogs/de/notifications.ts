// Catalog of the notifications (plan slice T5): the Settings section, the Space's notification
// level (its menu in the switcher, P-PRESENCE-SCALE section 4), the channel header's bell and the wording of the system
// notifications themselves. The sounds have no words.

import type { MuteDuration } from "../../../app/notifications/muteUntil";
import type { NotificationLevel } from "../../../app/notifications/notificationLevels";

export const notificationsMessages = {
  section: "Benachrichtigungen",
  title: "Benachrichtigungen",
  pushLabel: "Weck-Push",
  pushHint: "Holt neue Nachrichten, während Yappers geschlossen ist. Es werden keine Nachrichteninhalte gesendet.",
  pushPrivacy: "Im privaten Modus standardmäßig aus.",
  pushUnsupported: "Weck-Push ist nicht verfügbar.",
  pushEnabled: "Weck-Push eingeschaltet.",
  pushDisabled: "Weck-Push ausgeschaltet.",
  pushFailed: "Weck-Push konnte nicht aktualisiert werden. Versuche es erneut.",
  pushPending: "Weck-Push wird aktualisiert…",

  mobileSystemTitle: "Systembenachrichtigungen",
  mobileEnable: "Systembenachrichtigungen anzeigen",
  mobileChannelName: "Nachrichten und Freundschaftsanfragen",
  mobileHiddenBody: "Du hast neue Aktivität in Yappers.",
  mobileSilentChannelName: "Stille Nachrichten und Freundschaftsanfragen",
  mobileCallChannelName: "Eingehende Anrufe",
  mobileTransferChannel: "Dateiübertragungen",
  mobileTransferTitle: "Dateien werden übertragen",
  mobileTransferBody: (count: string): string => {
    const plural = new Intl.PluralRules("de-DE").select(Number(count));
    return plural === "one" ? "1 Übertragung läuft" : `${count} Übertragungen laufen`;
  },
  backgroundConnection: "Im Hintergrund verbunden bleiben",
  backgroundConnectionDescription: "Schnellere Zustellung, während Yappers im Hintergrund ist. Zeigt dauerhaft eine Benachrichtigung und verbraucht mehr Akku.",
  batteryOptimized: "Android kann Yappers im Hintergrund stoppen, um Akku zu sparen.",
  batteryOptimizedAction: "Erlauben",
  mobilePermissionLoading: "Berechtigung für Systembenachrichtigungen wird geprüft…",
  mobilePermissionAllowed: "Systembenachrichtigungen sind erlaubt.",
  mobilePermissionBlocked: "Systembenachrichtigungen sind blockiert. Erlaube sie hier oder in den Android-Einstellungen.",
  mobileChannelBlocked: "Ein oder mehrere Benachrichtigungskanäle sind in den Android-Einstellungen blockiert.",
  mobilePermissionFailed: "Die Einstellungen für Systembenachrichtigungen konnten nicht gelesen werden. Prüfe die Android-Einstellungen.",
  mobilePermissionRequest: "Benachrichtigungen erlauben",
  mobileOpenSystemSettings: "Android-Einstellungen öffnen",
  mobileFullScreenCalls: "Ermöglicht Anrufe auf dem Sperrbildschirm",
  mobileFullScreenAction: "Einstellungen öffnen",


  iosOpenSystemSettings: "iOS-Einstellungen öffnen",
  iosPermissionBlocked: "Systembenachrichtigungen sind blockiert. Erlaube sie hier oder in den iOS-Einstellungen.",
  iosPermissionFailed: "Benachrichtigungseinstellungen konnten nicht gelesen werden. Prüfe die iOS-Einstellungen.",
  iosSoundLimited: "Benachrichtigungstöne sind in den iOS-Einstellungen aus.",
  iosDeliveryScope: "Hängt von iOS und Weck-Push ab.",
  iosSoundScope: "Benachrichtigungstöne folgen den iOS-Einstellungen.",
  mobileSystemUnavailable: "Systembenachrichtigungen sind noch nicht verfügbar. Die Töne unten spielen, solange Yappers offen ist.",
  mobileDoNotDisturbDescription: "Schaltet Benachrichtigungen hier stumm. Oberflächentöne und Tippfeedback bleiben an.",
  haptics: "Haptisches Feedback",

  description:
    "Benachrichtigungen, Töne und Nicht stören auf diesem Gerät.",
  desktop: "Desktop-Benachrichtigungen anzeigen",

  showContent: "Nachrichteninhalt anzeigen",
  showContentDescription:
    "Aus: Benachrichtigungen sagen nur, dass eine neue Nachricht da ist.",
  soundsGroup: "Töne",
  sounds: "Benachrichtigungstöne abspielen",

  volume: "Lautstärke",
  volumePercent: (percent: number): string => `${percent}%`,
  testSound: "Testton abspielen",
  uiSoundsGroup: "Oberflächentöne",
  uiSounds: "Oberflächentöne abspielen",

  uiVolume: "Lautstärke der Oberfläche",
  clickSounds: "Klickgeräusche bei Schaltflächen abspielen",

  doNotDisturb: "Nicht stören",
  doNotDisturbDescription:
    "Schaltet alle Benachrichtigungen hier stumm. Oberflächentöne und Zähler für Ungelesenes bleiben.",

  spaceNotifications: "Benachrichtigungen",
  notificationLevel: (level: NotificationLevel): string => {
    switch (level) {
      case "all":
        return "Alle Nachrichten";
      case "mentions":
        return "Nur Erwähnungen";
      case "nothing":
        return "Nichts";
    }
  },
  muteChannel: "Kanal stummschalten",
  mute: {
    mute: "Stummschalten",
    unmute: "Ton an",
    muteChannel: "Kanal stummschalten",
    unmuteChannel: "Kanaltöne wieder an",
    muteChat: "Chat stummschalten",
    unmuteChat: "Chattöne wieder an",
    duration: (duration: MuteDuration): string => {
      switch (duration) {
        case "15m":
          return "15 Minuten";
        case "1h":
          return "1 Stunde";
        case "8h":
          return "8 Stunden";
        case "24h":
          return "24 Stunden";
        case "forever":
          return "Bis ich es wieder einschalte";
      }
    },
    /** `remaining` is null for a mute that lasts until it is turned back on. */
    status: (remaining: { unit: "minutes" | "hours"; amount: number } | null): string =>
      remaining === null
        ? "Stumm \u{b7} bis du es wieder einschaltest"
        : `Stumm \u{b7} noch ${remaining.amount} ${remaining.unit === "minutes" ? "Min." : "Std."}`,
  },
  conversationGone: "Diese Unterhaltung ist nicht mehr verfügbar.",
  muteLimitReached: "Zu viele Spaces oder Kanäle stummgeschaltet. Hebe bei einem die Stummschaltung auf, um einen weiteren stummzuschalten.",
  toast: {
    newMessage: "Neue Nachricht",
    newMention: "Neue Erwähnung",
    inviteLink: "Einladungslink",
    friendCode: "Freundescode",
    code: "Code",
    newMessages: (count: string): string => {
      const plural = new Intl.PluralRules("de-DE").select(Number(count));
      return plural === "one" ? "1 neue Nachricht" : `${count} neue Nachrichten`;
    },
    summaryBody: (count: string, text: string): string => {
      const plural = new Intl.PluralRules("de-DE").select(Number(count));
      return `${plural === "one" ? "1 neue Nachricht" : `${count} neue Nachrichten`} \u{00b7} ${text}`;
    },
    channelTitle: (spaceName: string, channelName: string): string =>
      `${spaceName} \u{203a} #${channelName}`,
    channelOnlyTitle: (channelName: string): string => `#${channelName}`,
    channelBody: (sender: string, text: string): string => `${sender}: ${text}`,
    mentionBody: (sender: string, text: string): string => `${sender} hat dich erwähnt: ${text}`,
    unknownActor: "Unbekannte Person",
    friendRequestTitle: "Neue Freundschaftsanfrage",
    friendRequestBody: (name: string): string => `${name} möchte mit dir befreundet sein.`,
    friendRequestsTitle: "Neue Freundschaftsanfragen",
    friendRequestsBody: (count: string): string => {
      const plural = new Intl.PluralRules("de-DE").select(Number(count));
      return plural === "one" ? "1 Person möchte mit dir befreundet sein." : `${count} Personen möchten mit dir befreundet sein.`;
    },
    friendAcceptedTitle: "Freundschaftsanfrage angenommen",
    friendAcceptedBody: (name: string): string => `${name} hat deine Freundschaftsanfrage angenommen.`,
    lockedTitle: "Yappers",
    lockedBody: "Du hast neue Aktivität. Entsperre Yappers, um sie zu sehen.",
    untitledGroup: "Gruppenchat",
  },
};
