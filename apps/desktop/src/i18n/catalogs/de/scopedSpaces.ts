import { commandErrorMessage } from "../../commandErrors";
// Catalog for the scoped-protocol (ADR 0055) Space surface (plan slices
// S7b2b-d): the Space rail, channel sidebar, channel view, timeline,
// composer and their create dialogs, plus members/invites, join policy and
// requests, the Space avatar, categories/channel ordering, per-channel
// search and message attachments, (plan slice S36a) kick, ban, unban and
// leave, (plan slice S36b) roles and the Admin class, and (plan slice S36c)
// private, read-only and announcement channels and a channel's access
// list. It replaced the
// legacy room-protocol `spaces.ts` catalog at the S7b2e cutover.
//
// `errorMessage` covers every `ScopedErrorCode` (`bridge/scopedValidation.ts`)
// plus a closed set of purely local client-side validation codes no backend
// command ever returns (`scoped_avatar_*`, synthesized by
// `ScopedSpaceAvatarEditor.tsx` before it ever calls the bridge) -- not typed
// against that narrower union so both families share one switch instead of
// two error-rendering paths. S7b2d adds the legacy picker/selection codes
// `pickSpaceAttachments`/`discardSpaceAttachmentSelection`/
// `removeSpaceAttachmentSelectionFile` (reused as-is for the scoped
// composer, see `ScopedComposer.tsx`'s own doc) can return -- every code
// `state/attachment_selections.rs`'s own `map_attachment_selection_error` and
// `pick_space_attachments`'s/`discard_space_attachment_selection`'s/
// `remove_space_attachment_selection_file`'s own direct arms in
// `commands.rs` produce -- plus `space_authority_unavailable`,
// `state_unavailable`, `backend_unavailable` and `device_unlock_failed`,
// each independently reachable from those same calls or from the new
// `scoped_send_attachments`/`scoped_fetch_attachment`/
// `scoped_export_attachment` commands (see `scopedAttachmentsBridge.ts`'s
// own doc for why the latter three also surface the broader legacy codes,
// not only the closed `ScopedErrorCode` set). The device-unlock guard every
// scoped command runs can also return the `platform_vault_*` codes, which
// keep the shared actionable copy from `feedback.ts`.

import type { ScopedPermission } from "../../../bridge/scopedValidation";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";




export const scopedSpacesMessages = {
  relays: {
    title: "Space-Relay-Server",
    priority: "Deine eigenen Verbindungseinstellungen gehen vor.",
    change: "Ändern", view: "Anzeigen",
    server: (position: number) => `Server ${position}`,
    connected: "Verbunden",
    connecting: "Verbinden",
    unreachable: "Nicht erreichbar",
    latency: (milliseconds: number) => `${milliseconds} ms`,
    saved: "Space-Relay-Server aktualisiert.",
    none: "Für diesen Space sind keine Relays festgelegt.",
    invalid: "Gib bis zu drei verschiedene HTTPS-Serveradressen ohne Pfad ein.",
    clearTitle: "Die Space-Relays leeren?",
    clearDescription: "Nur die Serverpräferenzen dieses Space werden geleert.",
    // R7-4: a device-local switch; privacy mode uses a Space's own relays only once it is on.
    trust: "Dem Relay dieses Space vertrauen",
    trustHint: "Kann diesen Space schneller machen. Es funktioniert auch ohne.",
    trustChanged: "Das Relay dieses Space hat sich geändert. Erneut vertrauen?",
    trustFailed: "Deine Wahl wurde nicht gespeichert. Versuche es erneut.",
  },
  railTitle: "Spaces",
  railLoading: "Spaces werden geladen…",
  railEmptyTitle: "Noch keine Spaces",
  railEmptyDescription:
    "Erstelle einen Space, um mit eingeladenen Personen zu chatten.",
  railErrorTitle: "Spaces nicht verfügbar",
  ownerBadge: "Eigentümer",

  dashboardTitle: "Deine Spaces",
  dashboardSort: "Spaces sortieren",
  dashboardSortActivity: "Letzte Aktivität",
  dashboardSortName: "Name",
  dashboardSortUnread: "Ungelesen zuerst",
  dashboardSortDock: "Dock-Reihenfolge",
  dashboardNavSpaces: "Spaces nach letzter Aktivität",
  dashboardUnreadTitle: "Ungelesen und Erwähnungen",
  dashboardVoiceTitle: "Aktive Sprachchats",
  dashboardRecentTitle: "Letzte Kanäle",
  dashboardChannelsEmpty: "Keine Textkanäle verfügbar.",
  dashboardNoUnread: "Du bist auf dem neuesten Stand.",
  dashboardNoVoice: "Keine aktiven Sprachkanäle.",
  dashboardLoading: "Space-Aktivität wird geladen\u2026",
  dashboardRefreshFailed: "Die Space-Aktivität konnte nicht aktualisiert werden.",
  directoryOverflowTitle: "Space-Verzeichnis voll",
  directoryOverflow: (count: number) =>
    `${count === 1 ? "1 Space wird" : `${count} Spaces werden`} nicht aufgeführt, weil das Space-Verzeichnis des Kontos voll ist. Verlasse einen Space, um wieder Platz zu schaffen.`,
  dashboardUnknown: "Noch nicht verfügbar",
  dashboardOnlineUnknown: "Online-Zahl nicht verfügbar",
  dashboardNoActivity: "Letzte Aktivität nicht verfügbar",
  dashboardActivity: (when: string) => `Letzte Aktivität ${when}`,
  dashboardMembers: (count:number,formatted:string) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `${formatted} ${plural === "one" ? "Mitglied" : "Mitglieder"}`;
  },
  dashboardOnline: (count: string) => `${count} online`,
  dashboardMentions: (count:number,formatted:string) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `${formatted} ${plural === "one" ? "Erwähnung" : "Erwähnungen"}`;
  },
  dashboardMentionsAtLeast: (count:number,formatted:string) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `Mindestens ${formatted} ${plural === "one" ? "Erwähnung" : "Erwähnungen"}`;
  },
  dashboardMentionsPartial: "Einige Erwähnungen fehlen möglicherweise.",
  dashboardChannelInSpace: (channel: string, space: string) => `${channel} in ${space}`,
  dashboardVoicePeople:(count:number,formatted:string)=>{
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `${formatted} ${plural === "one" ? "Person" : "Personen"}`;
  },
  dashboardVoiceEmpty:"Niemand hier",
  dashboardPeopleMore: (count: string) => `+${count} weitere`,
  dashboardChannelsMore: (count: string) => {
    const plural = new Intl.PluralRules("de-DE").select(Number(count));
    return `+${count} weitere ${plural === "one" ? "Kanal" : "Kanäle"}`;
  },
  dashboardVoiceMore: (count: string) => {
    const plural = new Intl.PluralRules("de-DE").select(Number(count));
    return `+${count} weitere ${plural === "one" ? "Sprachraum" : "Sprachräume"}`;
  },

  createSpace: "Space erstellen",
  createSpaceDialogTitle: "Einen Space erstellen",
  spaceNameLabel: "Space-Name",
  spaceNameRequired: "Gib einen Space-Namen ein.",

  sidebarLoading: "Kanäle werden geladen…",
  sidebarErrorTitle: "Kanäle nicht verfügbar",
  sidebarEmpty: "Erstelle einen Text- oder Sprachkanal, um zu starten.",
  uncategorisedChannels: "Kanäle",
  selectChannelPrompt: "Wähle einen Kanal, um seine Nachrichten zu sehen.",

  createChannel: "Kanal erstellen",
  createChannelDialogTitle: "Einen Kanal erstellen",
  channelNameLabel: "Kanalname",
  channelNameRequired: "Gib einen Kanalnamen ein.",

  create: "Erstellen",
  creating: "Wird erstellt…",
  cancel: "Abbrechen",
  retry: "Erneut versuchen",

  invalidLinkTitle: "Dieser Link ist ungültig.",
  invalidLinkDescription:
    "Dieser Space oder Kanal ist nicht auf diesem Gerät.",
  backToSpaces: "Zurück zu Spaces",

  timelineLoading: "Nachrichten werden geladen…",
  timelineErrorTitle: "Nachrichten nicht verfügbar",
  catchingUpLine: "Dieser Kanal wird von den Mitgliedern des Space geladen.",
  timelineLabel: (channelName: string) => `Nachrichten in ${channelName}`,
  loadOlder: "Ältere Nachrichten laden",
  loadingOlder: "Ältere Nachrichten werden geladen…",
  loadingNewer: "Neuere Nachrichten werden geladen…",

  editedMarker: "(bearbeitet)",
  arrivedAfterRemoval: "nach dem Entfernen eingegangen",
  // The Space double tick (plan slice M07e2, owner decision 57): never a
  // claim that the message was read.
  messageSent: "Gesendet",
  messageDelivered: "Zugestellt",
  deletedMessage: "Nachricht gelöscht",
  keyPendingMessage: "Warten auf das Entsperren dieser Nachricht…",
  // #168: the (?) on the first message of a run of locked messages.
  keyPendingTipLabel: "Über gesperrte Nachrichten",
  keyPendingTipNote:
    "Der Schlüssel dieser Nachricht wird von anderen Mitgliedern geholt. Das kann ein paar Minuten dauern; sie öffnet sich von selbst.",
  contentPendingMessage: "Der Nachrichteninhalt wird noch heruntergeladen…",
  malformedMessage: "Diese Nachricht konnte nicht angezeigt werden.",
  emptyMessageContent: "(kein Inhalt)",

  // Received attachments (S7b2d, brief item 3).
  attachmentSave: "Speichern…",
  attachmentSaving: "Wird gespeichert…",
  attachmentSaved: (destination: string) => `Gespeichert unter ${destination}`,
  attachmentDownload: "Herunterladen",
  attachmentPending: "Warten…",
  attachmentUnavailable: "Nicht verfügbar",
  attachmentWaitingHolder: "Warten, bis jemand, der diese Datei hat, online kommt",
  attachmentPaused: (received: string, total: string) => `Pausiert, ${received} von ${total}`,
  attachmentRetrying: (received: string, total: string) => `Neuer Versuch, ${received} von ${total}`,
  attachmentRetryingShort: "Neuer Versuch",
  attachmentRetry: "Erneut versuchen",
  attachmentWaitSenderOffline: "Der Absender ist offline. Der Download läuft, sobald er zurück ist",
  attachmentWaitNetworkOffline: "Du bist offline. Es geht weiter, sobald du wieder online bist",
  attachmentWaitNoHolder: "Niemand mit dieser Datei war erreichbar. Es wird automatisch erneut versucht",
  attachmentRetryStillWaiting: "Weiterhin niemand zum Herunterladen. Es wird automatisch weiter versucht",
  attachmentRetryNothing: "Nichts zu wiederholen: dieser Download wartet nicht mehr",
  attachmentCancelWait: "Download abbrechen",
  attachmentHeld: "Zurückgehalten",
  attachmentNewcomerHeld: "Dateien wie diese von neuen Mitgliedern werden eine Weile zurückgehalten",

  editMessage: "Nachricht bearbeiten",
  deleteMessage: "Nachricht löschen",
  saveEdit: "Speichern",
  cancelEdit: "Bearbeitung abbrechen",
  deleting: "Wird gelöscht…",

  composerPlaceholder: (channelName: string) => `Nachricht an #${channelName}`,
  send: "Senden",
  sending: "Wird gesendet…",

  // Composer attachments (S7b2d, brief item 2).
  attachFiles: "Dateien anhängen",

  unreadCount: (display: string) => `${display} ungelesen`,

  // Per-channel message search (S7b2d, brief item 1).
  searchOpen: "Nachrichten durchsuchen",
  searchClose: "Suche schließen",
  searchQueryPlaceholder: (channelName: string) => `In #${channelName} suchen`,
  searching: "Wird gesucht…",
  searchPrompt: "Durchsuche die Nachrichten dieses Kanals.",
  searchResultsEmpty: (query: string) => `Keine Nachrichten passen zu „${query}“.`,
  searchResultsErrorTitle: "Suche nicht verfügbar",
  searchResultsLabel: (channelName: string) => `Suchergebnisse in ${channelName}`,
  searchMore: "Weitere Ergebnisse",
  searchPrevious: "Neuere Ergebnisse",
  searchLoadingMore: "Weitere Ergebnisse werden geladen…",
  searchQueryRejectionMessage: (
    reason: "empty" | "too_long" | "control_characters",
  ): string => {
    switch (reason) {
      case "empty":
        return "Gib eine Suchanfrage ein.";
      case "too_long":
        return "Diese Suche ist zu lang.";
      case "control_characters":
        return "Entferne Sonderzeichen aus der Suche.";
    }
  },

  // Members and invites (S7b2c, brief items 1-2).
  members: "Mitglieder",
  memberPanelTitle: "Mitglieder",
  memberPanelLoading: "Mitglieder werden geladen…",
  memberPanelErrorTitle: "Mitglieder nicht verfügbar",
  memberPanelEmpty: "Noch keine Mitglieder.",
  closePanel: "Panel schließen",

  // Kick, ban, unban and leave (S36a).
  memberActions: (name: string) => `Mitgliederaktionen für ${name}`,
  removeMember: "Aus dem Space entfernen",
  removeMemberTitle: (name: string) => `${name} aus diesem Space entfernen?`,
  removeMemberDetail:
    "Die Person verliert den Zugriff auf die Kanäle dieses Space. Eine neue Einladung lässt sie wieder beitreten.",
  banMember: "Sperren",
  banMemberTitle: (name: string) => `${name} sperren?`,
  banMemberDetail:
    "Die Person verliert den Zugriff und kann nicht wieder beitreten, bis sie entsperrt wird.",
  leaveSpace: "Space verlassen",
  leaveSpaceTitle: "Diesen Space verlassen?",
  leaveSpaceDetail: "Du verlierst den Zugriff auf seine Kanäle. Nur eine neue Einladung lässt dich wieder beitreten.",
  leaveSpaceGone: "Du bist nicht mehr in diesem Space.",
  memberGone: (name: string) => `${name} ist nicht mehr in diesem Space.`,
  bannedHeading: "Gesperrt",
  unbanMember: "Entsperren",
  unbanMemberLabel: (name: string) => `${name} entsperren`,
  // The banned page of Space settings > Moderation (0.0.1 test #93).
  bansSearchLabel: "Gesperrte Person finden",
  bansSearchPlaceholder: "Nach Namen suchen",
  bansUnknownPerson: "Name nicht verfügbar",
  bansEmpty: "Niemand ist gesperrt.",
  bansNoMatch: "Keine gesperrte Person hat diesen Namen.",
  bansLoading: "Gesperrte Personen werden geladen",
  bansMeta: (date: string | null, by: string | null): string =>
    date !== null && by !== null ? `Gesperrt ${date} von ${by}` : date !== null ? `Gesperrt ${date}` : by !== null ? `Gesperrt von ${by}` : "Gesperrt",
  unbanTitle: (name: string) => `${name} entsperren?`,
  unbanDetail: "Die Person kann dem Space mit einer neuen Einladung wieder beitreten.",
  unbanned: (name: string) => `${name} wurde entsperrt.`,
  spaceDepartedNotice: (name: string) => `Du bist kein Mitglied von ${name} mehr.`,

  // P-MODERATION-SCALE: purges, prunes, slow mode and the new-member wait.
  deleteRecentMessages: "Letzte Nachrichten löschen",
  deleteRecentMessagesTitle: (name: string) => `Nachrichten von ${name} löschen?`,
  deleteRecentMessagesDetail:
    "Die Nachrichten verschwinden für alle, mit ihren Anhängen und Reaktionen. Das kann nicht rückgängig gemacht werden.",
  deleteMessagesConfirm: "Nachrichten löschen",
  purgeWindowLabel: "Nachrichten von",
  banPurgeLabel: "Auch die Nachrichten der Person löschen",
  purgeWindows: {
    none: "Keine löschen",
    hour: "Letzte Stunde",
    day: "Letzte 24 Stunden",
    week: "Letzte 7 Tage",
    all: "Gesamter Zeitraum",
  },
  purgeCounting: "Wird gezählt…",
  purgeCount: (count: number, formatted: string) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `Mindestens ${formatted} ${plural === "one" ? "Nachricht" : "Nachrichten"} auf diesem Gerät.`;
  },
  modifiedClientNote: "Eine veränderte App könnte Kopien behalten.",
  pruneHeading: "Alte Nachrichten",
  pruneHint: "Lösche alte Nachrichten in allen Kanälen, um Platz freizugeben.",
  pruneOpen: "Alte Nachrichten löschen…",
  pruneTitle: "Alte Nachrichten löschen?",
  pruneDetail:
    "Nachrichten, die älter sind, verschwinden für alle, mit ihren Anhängen. Das kann nicht rückgängig gemacht werden.",
  pruneAgeLabel: "Älter als",
  pruneAges: { month: "30 Tage", quarter: "90 Tage", half: "6 Monate", year: "1 Jahr" },
  pruneKeepPinned: "Angeheftete Nachrichten behalten",
  pruneCount: (messages: string, attachments: string, oldest: string) =>
    `Mindestens ${messages} Nachrichten und ${attachments} Anhänge auf diesem Gerät, die älteste von ${oldest}.`,
  pruneNothing: "Nichts so Altes auf diesem Gerät.",
  pruneTypePrompt: (space: string) => `Tippe ${space} ein, um zu bestätigen`,
  slowModeLabel: "Slow-Modus",
  slowModeHint: "Wie lange Mitglieder zwischen Nachrichten warten.",
  slowModeChoice: (seconds: number) =>
    seconds === 0
      ? "Aus"
      : seconds < 60
        ? `${seconds}s`
        : seconds < 3_600
          ? `${seconds / 60}m`
          : `${seconds / 3_600}h`,
  newMemberWaitLabel: "Wartezeit für neue Mitglieder",
  newMemberWaitHint:
    "Wie lange neue Mitglieder warten, bevor sie schreiben. Am ersten Tag sind auch Links, Dateien und Erwähnungen begrenzt.",
  newMemberWaitChoice: (minutes: number) => (minutes === 0 ? "Aus" : `${minutes} Minuten`),
  settingSaveFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Ayrıntı kodu:") ? reason : `Nicht gespeichert. ${reason}`,
  waitTime: (minutes: number, seconds: number) =>
    minutes > 0 ? `${minutes}m ${String(seconds).padStart(2, "0")}s` : `${seconds}s`,
  composerTooFast: (wait: string) => `Du sendest Nachrichten zu schnell. Warte ${wait}.`,
  composerSlowModeWait: (wait: string) => `Slow-Modus. Du kannst in ${wait} wieder senden.`,
  composerNewMemberWait: (wait: string) => `Neue Mitglieder warten vor dem Schreiben: noch ${wait}.`,
  composerSlowModeOn: (interval: string) => `Slow-Modus: ${interval}`,
  // #56: a newcomer's first day in a Space with a new-member wait, said before a send.
  newcomerLeft: (left: { unit: "hour" | "minute"; value: number }) => (left.unit === "hour" ? `${left.value} Std.` : `${left.value} Min.`),
  composerNewcomer: (left: string) => `Neu hier: Links, Dateien und zusätzliche Erwähnungen werden in ${left} freigeschaltet`,
  composerNewcomerLink: (left: string) => `Links werden in ${left} freigeschaltet. Entferne den Link, um zu senden.`,
  composerNewcomerMentions: (left: string) => `Für die nächsten ${left} sind bis zu 3 Erwähnungen möglich. Entferne einige, um zu senden.`,
  attachNewcomer: (left: string) => `Dateien werden in ${left} freigeschaltet`,

  // The moderation pack: a member's timeout, removing several members at once, the raid shortcut and the join guard.
  timeoutMember: "Timeout",
  timeoutMemberTitle: (name: string) => `${name} ein Timeout geben?`,
  timeoutMemberDetail:
    "Die Person kann in diesem Space keine Nachrichten senden, bis es endet. Du kannst es vorzeitig beenden.",
  timeoutDurationLabel: "Dauer",
  timeoutDuration: (durationMs: number): string => {
    switch (durationMs) {
      case 60_000:
        return "60 Sekunden";
      case 300_000:
        return "5 Minuten";
      case 600_000:
        return "10 Minuten";
      case 3_600_000:
        return "1 Stunde";
      case 86_400_000:
        return "1 Tag";
      case 604_800_000:
        return "1 Woche";
      default:
        return `${Math.round(durationMs / 60_000)} Minuten`;
    }
  },
  timeoutRemove: "Timeout aufheben",
  timeoutRemoved: (name: string) => `${name} kann wieder Nachrichten senden.`,
  timeoutFailed: (name: string) => `Timeout von ${name} konnte nicht geändert werden`,
  memberTimedOut: (name: string) => `${name} hat ein Timeout.`,
  timedOutBadge: (left: string) => `Timeout · ${left}`,
  timeoutLeft: (left: { unit: "day" | "hour" | "minute" | "second"; value: number }) =>
    `${left.value} ${{ day: "Tg.", hour: "Std.", minute: "Min.", second: "Sek." }[left.unit]}`,
  composerTimedOut: (until: string) => `Du hast ein Timeout bis ${until}.`,
  composerOnboardingPending: "Schließe das Willkommen ab, um zu schreiben",
  selectMembers: "Mitglieder auswählen",
  selectMembersDone: "Auswahl beenden",
  selectionCount: (count: number) => `${count} ausgewählt`,
  selectMemberLabel: (name: string) => `${name} auswählen`,
  massRemove: "Entfernen",
  massRemoveTitle: (count: number) =>
    count === 1 ? "1 Mitglied aus diesem Space entfernen?" : `${count} Mitglieder aus diesem Space entfernen?`,
  massBanTitle: (count: number) => (count === 1 ? "1 Mitglied sperren?" : `${count} Mitglieder sperren?`),
  massRemoveConfirm: (count: number) => (count === 1 ? "1 Mitglied entfernen" : `${count} Mitglieder entfernen`),
  massBanConfirm: (count: number) => (count === 1 ? "1 Mitglied sperren" : `${count} Mitglieder sperren`),
  massRemoved: (count: number) => (count === 1 ? "1 Mitglied entfernt." : `${count} Mitglieder entfernt.`),
  massBanned: (count: number) => (count === 1 ? "1 Mitglied gesperrt." : `${count} Mitglieder gesperrt.`),
  massSkippedLine: (total: number, details: string) => `${total} übersprungen. ${details}`,
  massSkipReasons: {
    notAllowed: "Nicht erlaubt",
    privileged: "Admins und Moderatoren",
    notMember: "Nicht mehr Mitglied",
    alreadyBanned: "Bereits gesperrt",
  },
  raidLabel: "Neue Beitritte sperren",
  raidHint: "Sperre alle, die in diesem Zeitraum beigetreten sind. Praktisch bei einem Raid.",
  raidWindow: (minutes: number) =>
    minutes < 60 ? `Letzte ${minutes} Minuten` : minutes === 60 ? "Letzte Stunde" : `Letzte ${minutes / 60} Stunden`,
  raidAction: "Sperren…",
  raidNone: "In diesem Zeitraum ist niemand beigetreten.",
  raidBanTitle: (count: number) =>
    count === 1 ? "1 Person sperren, die kürzlich beigetreten ist?" : `${count} Personen sperren, die kürzlich beigetreten sind?`,
  lockdownLabel: "Lockdown",
  lockdownHint: "Solange er an ist, wird jeder neue Beitritt abgelehnt.",
  joinRateLabel: "Beitrittslimit",
  joinRateHint: "Beitritte über dem Limit warten auf Genehmigung.",
  joinRateChoice: (joins: number) => (joins === 0 ? "Aus" : `${joins} Beitritte`),
  joinRateWindowLabel: "Zeitraum des Limits",
  joinRateWindowChoice: (minutes: number) =>
    minutes === 60 ? "1 Stunde" : minutes === 1 ? "1 Minute" : `${minutes} Minuten`,

  // Roles and the Admin class (S36b, owner decision 30).
  adminBadge: "Admin",
  memberRolesLabel: (name: string) => `Rollen von ${name}`,
  moreRoles: (names: string) => `Weitere Rollen: ${names}`,
  memberMenuLabel: "Mitgliederaktionen",
  memberRolesMenu: "Rollen",
  memberRoleFailed: (roleName: string) => `${roleName} konnte nicht geändert werden`,
  manageRoles: "Rollen verwalten",
  manageRolesLabel: (name: string) => `Rollen von ${name} verwalten`,
  memberRolesEmpty: "Noch keine Rollen. Erstelle eine in den Space-Einstellungen.",
  roleAssignTitle: (name: string, role: string) => `${name} die Rolle ${role} geben?`,
  roleAssignDetail: (role: string) => `Die Person erhält jede Berechtigung, die ${role} mitbringt.`,
  roleAssignConfirm: "Rolle geben",
  roleRemoveTitle: (name: string, role: string) => `${role} von ${name} entfernen?`,
  roleRemoveDetail: (role: string) => `Die Person verliert jede Berechtigung, die ${role} mitbringt.`,
  roleRemoveConfirm: "Rolle entfernen",
  roleNotGrantableHint: "Sie enthält eine Berechtigung, die du nicht hast.",
  roleUpdating: "Wird gespeichert…",
  makeAdmin: "Zum Admin machen",
  makeAdminTitle: (name: string) => `${name} zum Admin machen?`,
  makeAdminDetail:
    "Admins haben jede Berechtigung. Nur du kannst sie entfernen.",
  removeAdmin: "Admin entfernen",
  removeAdminTitle: (name: string) => `${name} als Admin entfernen?`,
  removeAdminDetail:
    "Die Person behält nur die Berechtigungen, die ihre Rollen und die Standardwerte dieses Space vergeben.",
  // P-SPACE-AUTHZ section 4: a role manager cuts what a member still does with what a change took.
  // A member's person actions, for every reader.
  memberMessage: "Nachricht",
  memberAddFriend: "Freund hinzufügen",
  memberAddFriendSending: "Anfrage wird gesendet…",
  memberBlock: "Blockieren…",
  memberUnblock: "Blockierung aufheben…",
  memberRemoveFriend: "Freund entfernen…",
  // Ownership offer (ADR 0063): the owner offers the Space to another member; nothing moves until they accept.
  offerOwnership: "Eigentum anbieten",
  offerOwnershipEllipsis: "Eigentum anbieten…",
  offerOwnershipTitle: (space: string, name: string) => `${space} ${name} anbieten?`,
  offerOwnershipDetail: (_name: string) =>
    `Die Person kann annehmen und Eigentümer werden. Bis dahin bleibst du Eigentümer; sobald sie annimmt, verlierst du deine Eigentümerrechte und sie kann deinen Admin-Status entfernen.`,
  offerInviteWarning:
    "Von dir erstellte Einladungslinks und -codes funktionieren nach der Annahme nicht mehr, es sei denn, du behältst die Berechtigung, Personen einzuladen.",
  offerContinue: "Weiter",
  offerConfirmTitle: (space: string) => `Eigentum an ${space} anbieten?`,
  offerConfirmDetail: (name: string) => `Nichts ändert sich, bis ${name} annimmt.`,
  // The words before and after the quoted name the owner types (the Space's, else the heir's).
  offerTypeBefore: (_kind: "space" | "owner") => "Tippe",
  offerTypeAfter: (kind: "space" | "owner") =>
    kind === "space" ? "ein, um es anzubieten." : "ein, um es der Person anzubieten.",
  offerDone: (name: string, space: string) => `Eigentum an ${space} ${name} angeboten.`,
  offerRejected: "Nur der Eigentümer kann diesen Space anbieten, und nur einem anderen Mitglied.",
  memberNoLongerMember: (name: string) => `${name} ist kein Mitglied dieses Space mehr.`,
  offerSelf: "Du kannst dir den Space nicht selbst anbieten.",
  offerStale: "Das Eigentum an diesem Space hat sich inzwischen geändert.",
  offeredToWaiting: (name: string) => `An ${name} angeboten: wartet auf Annahme`,
  offerWithdraw: "Zurückziehen",
  offerWithdrawn: "Eigentumsangebot zurückgezogen.",
  ownershipOfferFrom: (owner: string, space: string) =>
    `${owner} hat dir das Eigentum an ${space} angeboten`,
  ownershipAccept: "Eigentum annehmen",
  ownershipAcceptTitle: (space: string) => `Das Eigentum an ${space} annehmen?`,
  ownershipAcceptDetail:
    "Das Eigentum wechselt jetzt. Du kannst es nicht von selbst zurückgeben.",
  ownershipAccepted: (space: string) => `Du besitzt jetzt ${space}.`,
  ownershipDecline: "Ablehnen",
  ownershipDeclined: "Eigentumsangebot abgelehnt.",
  rolesLoading: "Rollen werden geladen…",
  rolesEmpty: "Noch keine Rollen.",
  createRole: "Rolle erstellen",
  createRoleTitle: "Eine Rolle erstellen",
  editRoleLabel: (name: string) => `Bearbeite ${name}`,
  editRoleTitle: (name: string) => `${name} bearbeiten`,
  deleteRole: "Löschen",
  deleteRoleLabel: (name: string) => `Lösche ${name}`,
  deleteRoleTitle: (name: string) => `Die Rolle ${name} löschen?`,
  deleteRoleDetail: "Alle, die sie haben, verlieren ihre Berechtigungen. Das kann nicht rückgängig gemacht werden.",
  roleNameLabel: "Rollenname",
  roleNameRequired: "Gib einen Rollennamen ein.",
  roleNameInvalid: "Verwende einen kürzeren Namen ohne Sonderzeichen.",
  roleMemberCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Mitglied" : `${count} Mitglieder`;
  },
  rolePermissionSummary: (labels: readonly string[], more: number): string => {
    if (labels.length === 0) return "Keine Berechtigungen";
    const named = labels.join(", ");
    return more > 0 ? `${named} +${more} weitere` : named;
  },
  permissionNotHeldHint: "Du hast diese Berechtigung nicht, daher kannst du sie nicht vergeben.",
  roleAllPermissions: "Alle Berechtigungen",
  roleAllPermissionsDetail: "Wählt jede Berechtigung. Nur der Space-Eigentümer kann Admins ernennen.",
  roleMaskRestrictedTitle: "Rolle kann nicht gespeichert werden",
  roleMaskRestricted: "Um zu speichern, entferne ausgewählte Berechtigungen, die du nicht hast, oder bitte jemanden, der sie hat.",
  roleAllPermissionsNotHeld: "Du brauchst jede Berechtigung, um diese Abkürzung zu verwenden.",
  permissionGroupLabel: (group: "general" | "voice" | "moderation" | "management"): string => {
    switch (group) {
      case "general":
        return "Allgemein";
      case "voice":
        return "Sprachchat";
      case "moderation":
        return "Moderation";
      case "management":
        return "Verwaltung";
    }
  },
  permissionLabel: (permission: ScopedPermission): string => {
    switch (permission) {
      case "add_reactions":
        return "Reaktionen hinzufügen";
      case "attach_files":
        return "Dateien anhängen";
      case "view_channel":
        return "Kanäle ansehen";
      case "send_message":
        return "Nachrichten senden";
      case "join_voice":
        return "Sprachkanal beitreten";
      case "speak":
        return "Sprechen";
      case "stream":
        return "Streamen";
      case "use_soundboard":
        return "Soundboard verwenden";
      case "delete_others_messages":
        return "Nachrichten anderer löschen";
      case "kick":
        return "Mitglieder entfernen";
      case "ban":
        return "Mitglieder sperren";
      case "unban":
        return "Mitglieder entsperren";
      case "invite":
        return "Personen einladen";
      case "install_app":
        return "Apps installieren";
      case "manage_channels":
        return "Kanäle verwalten";
      case "manage_expressions":
        return "Emoji und Sticker verwalten";
      case "manage_roles":
        return "Rollen verwalten";
      case "manage_sounds":
        return "Sounds verwalten";
      case "manage_space":
        return "Space verwalten";
      case "mirror_space":
        return "Diesen Space spiegeln";
      case "edit_info":
        return "Space-Details bearbeiten";
      case "moderate_members":
        return "Mitglieder mit Timeout belegen";
      case "moderate_messages":
        return "Nachrichten moderieren";
      case "pin_messages":
        return "Nachrichten anheften";
      case "create_threads":
        return "Threads starten";
      case "send_in_threads":
        return "In Threads schreiben";
      case "manage_threads":
        return "Threads verwalten";
    }
  },

  // Private, read-only and announcement channels (S36c, owner decisions 32 and 34).
  privateChannel: "Privater Kanal",
  channelGranteesLegend: "Wer lesen und schreiben kann",
  granteeEveryone: "Alle",
  granteeDeletedRole: "Gelöschte Rolle",
  granteeYou: (name: string) => `${name} (du)`,
  channelModeLabel: (mode: "read_write" | "read_only"): string =>
    mode === "read_write" ? "Lesen und schreiben" : "Nur lesen",
  readOnlyChannelNote: "Du kannst diesen Kanal lesen, aber nicht darin schreiben.",
  channelSettings: "Kanaleinstellungen",
  channelSettingsTitle: (channelName: string) => `Einstellungen von #${channelName}`,
  channelAccessHeading: "Zugriff",
  channelAccessLoading: "Zugriff wird geladen…",
  channelAccessPrivateNote:
    "Privat: Nur diese Personen, der Eigentümer und Admins können ihn lesen.",
  channelAccessOpenNote: "Jedes Mitglied kann diesen Kanal lesen.",
  revokeAccess: "Entfernen",
  revokeAccessLabel: (name: string) => `Zugriff für ${name} entfernen`,
  revokeAccessTitle: (name: string) => `Zugriff für ${name} entfernen?`,
  revokeAccessDetail:
    "Die Person verliert den Zugriff, es sei denn, eine Rolle oder der Admin-Status erlaubt ihn weiterhin.",
  addAccessHeading: "Zugriff hinzufügen",
  addAccessGranteeLabel: "Mitglied oder Rolle",
  addAccessGranteePlaceholder: "Wähle, wer…",
  addAccessGranteeRequired: "Wähle ein Mitglied oder eine Rolle.",
  addAccessModeLabel: "Berechtigung",
  addAccess: "Hinzufügen",
  addAccessNoneLeft: "Alle, die hinzugefügt werden könnten, haben bereits Zugriff.",
  addAccessRule: "Regel hinzufügen",
  editAccessLabel: (name: string) => `Zugriff für ${name} bearbeiten`,
  editAccessTitle: (name: string) => `Zugriff für ${name}`,
  saveAccess: "Speichern",
  editAccessNeedsAnotherGrant: "Behalte eine andere Zugriffsregel für dich, bevor du diese bearbeitest.",
  addAccessHistoryLabel: "Kann frühere Nachrichten sehen",

  // A channel's permission rules (7f): what a role or everyone may add, attach, pin or stream here.
  channelPermissionsHeading: "Berechtigungen",
  channelPermissionsLoading: "Berechtigungen werden geladen…",
  channelPermissionsEmpty: "Keine Regeln. Mitglieder verwenden hier die Berechtigungen des Space.",
  addPermissionRuleHeading: "Berechtigungsregel hinzufügen",
  permissionRuleTargetLabel: "Rolle oder alle",
  permissionRuleTargetRequired: "Wähle eine Rolle oder Alle.",
  editPermissionRuleLabel: (name: string) => `Berechtigungen für ${name} bearbeiten`,
  editPermissionRuleTitle: (name: string) => `Berechtigungen für ${name}`,
  permissionChoiceLabel: (choice: "inherit" | "allow" | "deny"): string => {
    switch (choice) {
      case "inherit":
        return "Standard";
      case "allow":
        return "Erlauben";
      case "deny":
        return "Verweigern";
    }
  },
  permissionRuleAllowed: (labels: string) => `Erlauben: ${labels}`,
  permissionRuleDenied: (labels: string) => `Verweigern: ${labels}`,
  removePermissionRule: "Entfernen",
  removePermissionRuleLabel: (name: string) => `Die Regel für ${name} entfernen`,
  removePermissionRuleTitle: (name: string) => `Die Regel für ${name} entfernen?`,
  removePermissionRuleDetail: "Berechtigungen in diesem Kanal gehen zurück auf das, was der Space vergibt.",
  removeCategoryPermissionRuleDetail: "Berechtigungen in dieser Kategorie gehen zurück auf das, was der Space vergibt.",
  categoryPermissionsTitle: (name: string) => `Berechtigungen von ${name}`,
  categoryPermissionsEmpty: "Keine Regeln. Mit dieser Kategorie synchronisierte Kanäle verwenden die Berechtigungen des Space.",
  // A channel's standing against its category's permissions (synced or its own).
  syncWithCategory: "Mit Kategorie synchronisieren",
  syncWithCategoryTitle: (channel: string, category: string) => `#${channel} mit ${category} synchronisieren?`,
  syncWithCategoryDetail: "Die eigenen Berechtigungsregeln des Kanals werden durch die der Kategorie ersetzt.",
  syncWithCategoryConfirm: "Synchronisieren",
  syncedWithCategoryToast: "Mit der Kategorie synchronisiert",
  permissionsSyncedWith: (category: string) => `Synchronisiert mit ${category}`,
  permissionsFollowTip: "Ein Kanal folgt einer Kategorie erst, wenn du sie anwendest. Verschieben ändert nichts.",
  permissionsFollows: (name: string, archived: boolean): string => (archived ? `Folgt ${name} (gelöscht)` : `Folgt ${name}`),
  keepOwn: "Als eigene behalten",
  keepOwnTitle: (channel: string) => `Die Berechtigungen von #${channel} als eigene behalten?`,
  keepOwnDetail: "Für Mitglieder ändert sich jetzt nichts. Spätere Änderungen an der Kategorie erreichen den Kanal nicht mehr.",
  keptOwnToast: "Die Berechtigungen gehören jetzt dem Kanal",
  moveSyncTitle: (category: string) => `Die Einstellungen von ${category} anwenden?`,
  moveSyncDetail: "Das Verschieben eines Kanals ändert nie, wer was tun kann. Wende die Einstellungen der Kategorie an oder behalte die Berechtigungen des Kanals.",
  moveKeepPermissions: "Berechtigungen behalten",
  permissionsOwn: "Eigene Berechtigungen",
  attachFilesNotAllowed: "Du kannst in diesem Kanal keine Dateien anhängen.",

  copyLink: "Link kopieren",
  copied: "Kopiert",
  copyFailed: "Kopieren in die Zwischenablage nicht möglich.",

  joinWithLink: "Mit Code oder Link beitreten",
  joinWithLinkTitle: "Einem Space beitreten",
  joinPreviewInviteOnly: "Dieser Space verlangt eine persönliche Einladung.",
  // The join screen's preview notice: the preview loads only when asked; Join never waits for it.
  joinPreviewNotice: {
    loading: "Space wird geladen…",
    failed: "Die Vorschau konnte nicht geladen werden. Du kannst trotzdem beitreten.",
    previewsOff: "Linkvorschauen sind in den Einstellungen aus, daher werden die Details des Space nicht geladen. Du kannst trotzdem beitreten.",
    privateMode: "Der private Modus ist an, daher wird keine Vorschau geladen. Du kannst trotzdem beitreten.",
    stillJoin: "Du kannst trotzdem beitreten.",
    retry: "Erneut versuchen",
  },
  spaceFull: "Dieser Space ist voll",
  joinLinkRequired: "Gib einen Einladungscode ein oder füge einen Link ein.",
  joinDisplayNameLabel: "Name für den Eigentümer",
  joinDisplayNameHint: "Wird nur angezeigt, wenn der Beitritt die Genehmigung des Eigentümers braucht.",
  joinNoteLabel: "Notiz an den Eigentümer",
  joinNoteTooLong: "Diese Notiz ist zu lang.",
  joinHistoryLabel: "Verlauf",
  joinHistoryLast7Days: "7 Tage",
  joinHistoryLast30Days: "30 Tage",
  joinHistoryLast90Days: "90 Tage",
  joinHistoryAll: "Alles",
  join: "Beitreten",
  joining: "Wird beigetreten…",
  close: "Schließen",

  // Join policy, join link and requests (S7b2c, brief item 3, owner decision 23).
  spaceSettings: "Space-Einstellungen",
  mirrorOnDevice: "Auf diesem Gerät spiegeln",
  mirrorBadge: "Spiegel",
  mirrorBadgeHelp: "Hält Verlauf und Dateien dieses Space verfügbar.",
  mirrorIndicator: "Dieses Gerät hält diesen Space für andere verfügbar",
  mirrorEnable: "Spiegel aktivieren",
  mirrorHelp: "Hält Verlauf und Dateien dieses Space hier für Mitglieder. Yappers muss laufen bleiben.",
  mirrorNotSaved: "Die Spiegel-Einstellung wurde nicht gespeichert. Versuche es erneut.",
  grantBotMirror: "Diesem Bot erlauben, den Space zu spiegeln",
  mirrorRole: "Space spiegeln",
  mirrorSpacePermissionDescription: "Kann eine vollständige Kopie dieses Space behalten und mit Mitgliedern teilen.",
  mirrorNotPermitted: "Deine Rolle erlaubt das Spiegeln dieses Space nicht.",
  mirrorRevoked: "Spiegeln beendet: Deine Rolle erlaubt es nicht mehr.",
  mirrorLimit: "Speicherlimit",
  mirrorLimitUnlimited: "Unbegrenzt",
  mirrorLimitCustom: "Eigenes",
  mirrorLimitCustomLabel: "Eigenes Limit",
  mirrorLimitCustomRange: "Mindestens 1 GB",
  mirrorUsage: (held: string, limit: string): string => `${held} von ${limit} auf diesem Gerät`,
  mirrorUsageUnlimited: (held: string): string => `${held} auf diesem Gerät (Unbegrenzt)`,
  mirrorAtLimit: "Spiegel-Limit erreicht: Für diesen Space werden keine neuen Dateien behalten.",
  mirrorOffTitle: "Den Spiegel ausschalten?",
  mirrorOffHelp: "Dieses Gerät behält und teilt Verlauf und Dateien dieses Space nicht mehr.",
  mirrorTurnOff: "Spiegel ausschalten",
  mirrorFreeKept: (size: string): string => `Auch die ${size} löschen, die für diesen Space behalten werden`,
  mirrorFreed: (size: string): string => `Die ${size}, die für diesen Space behalten wurden, gelöscht.`,
  mirrorPausedDiskFull: "Spiegeln pausiert: Diese Festplatte ist fast voll.",
  wakerOnDevice: "Schlafende Mitglieder aufwecken",
  wakerHelp: "Sendet ein inhaltsfreies Aufwecken über den eigenen Briefkasten jedes schlafenden Mitglieds, solange dieses Gerät geöffnet ist.",
  wakerNotSaved: "Der Aufweck-Schalter wurde nicht gespeichert. Versuche es erneut.",
  wakerNotPermitted: "Deine Rolle erlaubt nicht, die Mitglieder dieses Space aufzuwecken.",
  keysNeedUpdate: "Nach Entfernungen werden die Schlüssel hier erst rotiert, wenn du Yappers aktualisierst. Aktualisiere oder bitte den Eigentümer, sie zu rotieren.",
  settingsPanelTitle: "Space-Einstellungen",
  joinPolicyHeading: "Wer beitreten kann",
  joinPolicyLoading: "Beitrittsregel wird geladen…",
  joinPolicyLabel: (policy: "invite_only" | "approval" | "open"): string => {
    switch (policy) {
      case "invite_only":
        return "Nur mit Einladung";
      case "approval":
        return "Link, dann Genehmigung";
      case "open":
        return "Jeder mit einem Link";
    }
  },
  joinLinkCreate: "Beitrittslink erstellen",
  joinSettingsOpen: "Beitrittseinstellungen",
  joinLinkCreating: "Beitrittslink wird erstellt…",
  joinLinkUnavailable: "Lege die Regel so fest, dass Links erlaubt sind, bevor du einen erstellst.",
  // Join links as records (6e E1): their own expiry, use limit and approval.
  joinLinkExpiryLabel: "Läuft ab nach",
  joinLinkExpiry: (lifetimeMs: number | null): string => {
    if (lifetimeMs === null) return "Nie";
    const hours = lifetimeMs / 3_600_000;
    if (hours < 1) return `${Math.round(hours * 60)} Minuten`;
    const plural = new Intl.PluralRules("de-DE");
    if (hours < 24) return plural.select(hours) === "one" ? "1 Stunde" : `${hours} Stunden`;
    return hours === 24 ? "1 Tag" : `${hours / 24} Tage`;
  },
  joinLinkUsesLabel: "Max. Verwendungen",
  joinLinkUses: (uses: number | null): string => {
    if (uses === null) return "Kein Limit";
    const plural = new Intl.PluralRules("de-DE").select(uses);
    return plural === "one" ? "1 Verwendung" : `${uses} Verwendungen`;
  },
  joinLinkApprovalLabel: "Jeden Beitritt genehmigen",
  joinLinksHeading: "Aktive Links",
  joinLinksLoading: "Links werden geladen…",
  joinLinkUsed: (uses: number, maxUses: number | null): string => {
    if (maxUses === null) return `Verwendet: ${uses} Mal`;
    const plural = new Intl.PluralRules("de-DE").select(maxUses);
    return `${uses} von ${maxUses} ${plural === "one" ? "Verwendung" : "Verwendungen"}`;
  },
  joinLinkLeft: (remaining: Remaining | null): string => {
    if (remaining === null) return "Kein Ablauf";
    switch (remaining.unit) {
      case "expired":
        return "Abgelaufen";
      case "minutes":
        return `Noch ${remaining.count} Min.`;
      case "hours":
        return `Noch ${remaining.count} Std.`;
      case "days": {
        const plural = new Intl.PluralRules("de-DE").select(remaining.count);
        return `Noch ${remaining.count} ${plural === "one" ? "Tag" : "Tage"}`;
      }
    }
  },
  joinLinkStopped: "Funktioniert nicht mehr",
  joinLinkNeedsApproval: "Genehmigung",
  joinLinkOtherDevice: "Auf einem anderen Gerät erstellt",
  joinLinkCopyLabel: (index: number): string => `Link ${index} kopieren`,
  joinLinkRevoke: "Widerrufen",
  joinLinkRevokeLabel: (index: number): string => `Link ${index} widerrufen`,
  joinLinkRevokeTitle: "Diesen Link widerrufen?",
  joinLinkRevokeDetail: "Danach kann niemand mehr damit beitreten.",
  joinLinkRevokeConfirm: "Link widerrufen",
  joinSurge: (joins: number, until: string): string =>
    `Möglicher Raid: ${joins} Beitritte in der letzten Stunde. Beitritte über Links brauchen bis ${until} eine Genehmigung.`,

  // New member history policy (S35d, owner decision 55).
  historyPolicyHeading: "Nachrichtenverlauf",
  historyPolicyLoading: "Verlaufseinstellung wird geladen…",
  historyPolicyLabel: "Neuen Mitgliedern den Verlauf zeigen",
  historyPolicyHint: "Aus: Neue Mitglieder sehen nur Nachrichten nach ihrem Beitritt.",

  joinRequestsLoading: "Anfragen werden geladen…",
  joinRequestsErrorTitle: "Anfragen nicht verfügbar",
  joinRequestsEmpty: "Keine ausstehenden Anfragen.",
  joinRequestsRefused: (count: number, when: string | null): string => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    const base = plural === "one"
      ? "1 Anfrage wurde abgewiesen, weil die Liste voll war."
      : `${count} Anfragen wurden abgewiesen, weil die Liste voll war.`;
    return when === null ? base : `${base} Die letzte ${when}.`;
  },
  joinRequestUnnamed: "Jemand",
  approveRequest: "Genehmigen",
  denyRequest: "Ablehnen",
  // #35: the requests this device sent, in the Spaces list; #36: the requests an approver sees.
  pendingJoinsTitle: "Gesendete Anfragen",
  pendingJoinWaiting: "Warten auf Genehmigung",
  pendingJoinWaitingForMember: "Warten auf ein Mitglied",
  pendingJoinDeclined: "Anfrage abgelehnt",
  pendingJoinHoverWaiting: "Warte darauf, dass dich jemand reinlässt",
  pendingJoinHoverWaitingForMember: "Warte darauf, dass ein Mitglied online kommt und dich reinlässt",
  pendingJoinHoverDeclined: "Deine Anfrage wurde abgelehnt",
  pendingJoinUnnamed: "Ein Space",
  pendingJoinCancel: "Anfrage abbrechen",
  pendingJoinDismiss: "Verwerfen",
  pendingJoinCancelTitle: (name: string) => `Deine Anfrage zum Beitritt zu ${name} abbrechen?`,
  pendingJoinCancelDescription: "Du kannst mit demselben Code oder Link erneut fragen.",
  joinRequestSent: "Anfrage gesendet",
  joinRequestSentDetail: "Der Space erscheint in deiner Liste, während er auf Genehmigung wartet.",
  joinQueued: "Beitritt eingereiht",
  joinQueuedDetail: "Wir fragen erneut, wenn ein Mitglied online kommt.",
  joinDeclined: (name: string) => `${name} hat deine Anfrage abgelehnt`,
  openSpace: "Öffnen",
  joinRequestsReview: "Prüfen",
  joinRequestsTitle: "Beitrittsanfragen",
  joinRequestsCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Beitrittsanfrage" : `${count} Beitrittsanfragen`;
  },
  approveAllRequests: (count: number) => `Alle genehmigen (${count})`,
  approveAllTitle: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Anfrage genehmigen?" : `${count} Anfragen genehmigen?`;
  },
  approveAllDescription: "Jede Person tritt jetzt dem Space bei.",
  // #52: the person-or-role picker.
  searchPersonOrRolePlaceholder: "Personen oder Rollen suchen",
  searchPersonPlaceholder: "Personen suchen",
  searchPersonHint: "Tippe einen Namen ein, um Personen zu finden.",
  searchingMembers: "Wird gesucht…",
  searchMembersFailed: "Ergebnisse konnten nicht geladen werden. Versuche es erneut.",
  searchNoMatch: "Keine Treffer.",
  searchShowMore: "Mehr anzeigen",
  removeGrantee: (name: string) => `Entferne ${name}`,

  // Space avatar (S7b2c, brief item 4, owner decision 22).
  spaceAvatarLabel: (name: string) => `${name}-Symbol`,
  setAvatar: "Symbol festlegen",
  changeAvatar: "Symbol ändern",
  removeAvatar: "Symbol entfernen",

  // Categories and channel ordering (S7b2c, brief item 5).
  manageCategories: "Kategorien verwalten",
  manageCategoriesTitle: "Kategorien verwalten",
  newCategoryNameLabel: "Name der neuen Kategorie",
  categoryNameRequired: "Gib einen Kategorienamen ein.",
  createCategory: "Kategorie erstellen",
  categoriesEmpty: "Noch keine Kategorien.",
  categoryChannelCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Kanal" : `${count} Kanäle`;
  },
  archiveCategory: "Archivieren",
  moveChannelUp: "Kanal nach oben verschieben",
  moveChannelDown: "Kanal nach unten verschieben",
  moveChannelToCategory: "In Kategorie verschieben",

  // Text and voice channels (plan slice V9, owner decision 43); the type cards' own words are in
  // `createForms` (`channelKindLabel`).
  channelTypeLegend: "Kanaltyp",

  // The Spaces route rebuilt on the shell (plan 7.9, design-system 10.2 and 10.8).
  noSpacesNavNote: "Spaces, die du erstellst oder denen du beitrittst, erscheinen im Wechsler.",
  pickChannelTitle: "Wähle einen Kanal",
  noChannelsTitle: "Noch keine Kanäle",
  channelMissingTitle: "Dieser Kanal ist nicht hier",
  channelMissingDescription: "Er wurde gelöscht, oder du hast keinen Zugriff mehr darauf.",
  spaceDepartedTitle: "Kein Mitglied mehr",
  invitePeople: "Personen einladen",
  markAllRead: "Alle als gelesen markieren",
  markAllReadFailed: "Der Space konnte nicht als gelesen markiert werden.",
  spaceMenu: (name: string) => `${name}-Menü`,
  changeBackdrop: "Hintergrund ändern…",
  backdropTitle: (name: string) => `Hintergrund für ${name}`,
  backdropDescription: "Nur auf diesem Gerät.",
  backdropLegend: "Hintergrund",
  backdropSave: "Hintergrund speichern",
  optional: "Optional",
  channelActions: (channelName: string) => `Aktionen für #${channelName}`,
  moveFailed: (channelName: string) => `#${channelName} konnte nicht verschoben werden`,
  privateLabel: "Privat",
  readOnlyLabel: "Nur lesen",
  timelineDegradedTitle: "Kanal konnte nicht aktualisiert werden",
  removedMemberMayRead: "Ein entferntes Mitglied kann hier möglicherweise noch neue Nachrichten lesen, bis ein Admin online ist.",
  channelStartLine: "Dies ist der Anfang des Kanals.",
  channelStartDivider: (channelName: string) => `Anfang von #${channelName}`,
  groupStartDivider: (groupName: string) => `Anfang von ${groupName}`,
  groupStartWelcome: (groupName: string) => `Willkommen bei ${groupName}`,
  groupStartLine: "Dies ist der Anfang der Gruppe.",
  authorYou: "Du",
  today: "Heute",
  yesterday: "Gestern",
  jumpToNewest: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return count === 0 ? "Zum Neuesten springen" : plural === "one" ? "1 neue Nachricht" : `${count} neue Nachrichten`;
  },
  newMessagesDivider: "Neue Nachrichten",
  newMessageAnnouncement: (name: string, text: string) => `${name}: ${text}`,
  olderFailed: "Ältere Nachrichten konnten nicht geladen werden.",
  newerFailed: "Neuere Nachrichten konnten nicht geladen werden.",
  messageActions: "Nachrichtenaktionen",
  copyText: "Text kopieren",
  deleteMessageTitle: "Diese Nachricht löschen?",
  deleteMessageDetail: (channelName: string) =>
    `Sie wird für alle in #${channelName} entfernt.`,
  deleteFailed: "Die Nachricht konnte nicht gelöscht werden",

  // Polls.
  pollCreate: "Umfrage erstellen",
  pollQuestion: "Frage",
  pollOption: "Option",
  pollAddOption: "Option hinzufügen",
  pollRemoveOption: "Option entfernen",
  pollSingleChoice: "Eine Antwort",
  pollMultipleChoice: "Mehrere Antworten",
  pollShowVoters: "Zeigen, wer abgestimmt hat",
  pollShowVotersNote: "Aus zeigt nur Zahlen. Stimmen sind weiterhin signiert, daher können Mitglieder, die nachsehen, erkennen, wer abgestimmt hat.",
  pollCountsOnly: "Nur Zahlen",
  pollNoEnd: "Kein Ende",
  pollOneHour: "1 Stunde",
  pollOneDay: "1 Tag",
  pollThreeDays: "3 Tage",
  pollOneWeek: "1 Woche",
  pollVotes: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Stimme" : `${count} Stimmen`;
  },
  pollVoters: "Abstimmende",
  pollEnded: "Beendet",
  pollEnd: "Umfrage beenden",
  pollEndTitle: "Diese Umfrage beenden?",
  pollEndDetail: "Danach kann niemand mehr abstimmen. Die Ergebnisse bleiben sichtbar.",
  pollFailed: "Die Umfrage konnte nicht aktualisiert werden",
  pollCreateFailed: "Die Umfrage konnte nicht erstellt werden",
  pollVotersLoading: "Abstimmende werden geladen…",
  pollVotersEmpty: "Noch niemand hat diese Option gewählt.",
  pollLoadMore: "Mehr laden",
  pollVotersFailed: "Die Abstimmenden konnten nicht geladen werden.",
  pollOptionAria: (option: string, count: number, percent: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `${option}, ${plural === "one" ? "1 Stimme" : `${count} Stimmen`}, ${percent} Prozent`;
  },
  pollEndsIn: (label: string) => `Endet in ${label}`,
  pollCreateAction: "Erstellen",
  pollCounter: (used: number, max: number) => `${used}/${max}`,

  // Reactions and pins (S42d).
  reactionsLabel: "Reaktionen",
  addReaction: "Reaktion hinzufügen",
  reactionPickerLabel: "Reaktion auswählen",
  reactionChipLabel: (emoji: string, count: number, mine: boolean) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `${emoji} ${plural === "one" ? "1 Reaktion" : `${count} Reaktionen`}${mine ? ", auch deine" : ""}`;
  },
  reactorsLoading: "Reagierende werden geladen…",
  reactorsFailed: "Die Reagierenden konnten nicht geladen werden.",
  reactors: (names: readonly string[], more: number, emoji: string) =>
    `${names.join(", ")}${more > 0 ? ` und ${more} weitere` : ""} reagierten mit ${emoji}`,
  reactionFailed: "Deine Reaktion konnte nicht aktualisiert werden",
  pinMessage: "Nachricht anheften",
  unpinMessage: "Anheftung aufheben",
  pinnedMarker: "Angeheftet",
  pinFailed: "Die Nachricht konnte nicht angeheftet werden",
  unpinFailed: "Die Anheftung konnte nicht aufgehoben werden",
  pinnedMessages: "Angeheftete Nachrichten",
  pinnedPanelTitle: (channelName: string) => `Angeheftet in #${channelName}`,
  pinnedListLabel: (channelName: string) => `Angeheftete Nachrichten in #${channelName}`,
  pinnedClose: "Angeheftete Nachrichten schließen",
  pinnedLoading: "Angeheftete Nachrichten werden geladen…",
  pinnedErrorTitle: "Angeheftete Nachrichten konnten nicht geladen werden",
  pinnedEmpty: "Noch keine angehefteten Nachrichten in diesem Kanal.",
  pinnedMore: "Mehr anzeigen",
  pinnedLoadingMore: "Weitere angeheftete Nachrichten werden geladen…",
  pinnedMoreFailed: "Weitere angeheftete Nachrichten konnten nicht geladen werden.",
  messageSentDescription: "Auf diesem Gerät; noch an niemanden zugestellt",
  messageDeliveredDescription: "An ein Gerät einer anderen Person zugestellt",
  counter: (value: string, max: string) => `${value} / ${max}`,
  sendFailed: (reason: string) => reason.includes("Detail code:") || reason.includes("Ayrıntı kodu:") ? reason : `Konnte nicht senden. ${reason}`,
  sent: "Gesendet",
  // A message the send queue still holds (MC3 finding F2).
  messageQueued: "Wartet auf das Senden",
  messageSending: "Wird gesendet",
  messageNotSent: "Nicht gesendet",
  discardMessage: "Verwerfen",
  editingMessage: "Nachricht wird bearbeitet",
  keyEscape: "Esc",
  keyEnter: "Eingabe",
  editHintCancel: "zum Abbrechen,",
  editHintSave: "zum Speichern",
  editedMessageDeleted: "Diese Nachricht wurde gelöscht",
  composerLabel: (channelName: string) => `Nachricht an #${channelName}`,
  searchClear: "Suche leeren",
  searchResultsTitle: (channelName: string) => `Ergebnisse in #${channelName}`,
  searchResultCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Ergebnis" : `${count} Ergebnisse`;
  },
  searchNoneYet: "Noch keine Treffer. Ältere Nachrichten müssen noch durchsucht werden.",
  searchNoMore: "Keine weiteren Ergebnisse",
  searchMoreFailed: "Weitere Ergebnisse konnten nicht geladen werden.",
  searchJumpFurther: "Diese Nachricht liegt weiter zurück als der geladene Verlauf.",
  searchKeepLoading: "Weiter laden",
  searchJumpMissing: "Diese Nachricht ist nicht mehr im Verlauf des Kanals.",
  searchJumpFailed: "Ältere Nachrichten konnten nicht geladen werden. Versuche es erneut.",
  // Messages from someone the reader blocked (plan slice S40): collapsed until shown.
  blockedMessages: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Nachricht von einer Person, die du blockiert hast" : `${count} Nachrichten von einer Person, die du blockiert hast`;
  },
  blockedShow: "Anzeigen",
  blockedHide: "Ausblenden",
  spaceMenuUnnamed: "Space-Menü",
  channelMoved: (channelName: string) => `#${channelName} verschoben`,
  emptyChannelWelcome: (channelName: string) => `Willkommen in #${channelName}`,
  emptyChannelText: "Dies ist der Anfang des Kanals.",
  emptyChannelCaption: "Noch keine Nachrichten. Sag Hallo.",
  attachmentSavedOffline: "Auf dem Gerät",

  errorMessage: (code: string | null): string => commandErrorMessage("de", code, "scopedSpaces.errorMessage"),
} as const;
