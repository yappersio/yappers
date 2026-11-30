import { commandErrorMessage } from "../../commandErrors";
import type { ContactSnapshot } from "../../../bridge/backend";



export const peopleMessages = {
  restoreWaiting: "Wartet auf die Bestätigung des wiederhergestellten Kontakts.",
  unnamedFriend: (tag: string) => `Freund ${tag}`,
  unnamedPerson: (tag: string) => `Person ${tag}`,
  botBadge: "BOT",
  botBadgeLabel: "Bot",
  botBadgeHelp: "Ein automatisiertes Konto. Es liest und sendet hier Nachrichten wie ein Mitglied.",
  aiBadge: "KI",
  aiBadgeLabel: "Von einer KI gesteuert",
  aiBadgeHelp: "Ein KI-Modell steuert diesen Bot. Was der Bot hier lesen kann, kann an das Unternehmen gehen, das das Modell betreibt. Ein Space-Inhaber oder Admin hat es erlaubt und kann es stoppen.",
  title: "Personen",
  addFriend: "Person hinzufügen",
  friendInvite: "Freundeseinladung",
  prepareFriendInvite: "Freundeseinladung erneut versuchen",
  friendInviteUnavailable: "Die Freundeseinladung konnte nicht vorbereitet werden.",
  friendInvitePreparing: "Freundeseinladung wird vorbereitet…",
  showFriendInviteQr: "QR-Code anzeigen",
  search: "Personen suchen",
  searchResults: "Suchergebnisse für Personen",
  searchResultCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `${count} ${plural === "one" ? "Ergebnis" : "Ergebnisse"}`;
  },
  actions: "Aktionen",
  addUsingFriendInvite: "Mit dieser Einladung hinzufügen",
  pending: "Ausstehend",
  accepted: "Freunde",
  incomingRequestCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return `${count} eingehende ${plural === "one" ? "Anfrage" : "Anfragen"}`;
  },
  ignored: "Ignoriert",
  blocked: "Blockiert",
  accept: "Annehmen",
  ignore: "Ignorieren",
  block: "Blockieren",
  blockEllipsis: "Blockieren…",
  message: "Nachricht",
  messagePerson: (name: string) => `Nachricht an ${name}`,
  acceptPerson: (name: string) => `${name} annehmen`,
  blockPerson: (name: string) => `${name} blockieren`,
  moreActions: (name: string) => `Weitere Aktionen für ${name}`,
  blockContactTitle: "Person blockieren",
  blockContactDetail: (name: string) =>
    `${name} blockieren? Anfragen und Nachrichten dieser Person werden abgelehnt. In einem gemeinsamen Space kann sie deine Nachrichten weiterhin sehen und dich über andere Mitglieder hören.`,
  blockContactBoundary:
    "Dein bisheriger Nachrichtenverlauf bleibt erhalten.",
  unblock: "Blockierung aufheben",
  blockMemberTitle: (name: string) => `${name} blockieren?`,
  blockMemberDetail:
    "Die Nachrichten werden eingeklappt, du hörst nichts mehr von der Person, und eine bestehende Freundschaft endet. Die Person wird nicht darüber informiert. In einem gemeinsamen Space kann sie deine Nachrichten weiterhin sehen und dich über andere Mitglieder hören.",
  blockMemberAlready: "Diese Person ist bereits blockiert.",
  unblockPerson: (name: string) => `Blockierung von ${name} aufheben`,
  unblockTitle: (name: string) => `Blockierung von ${name} aufheben?`,
  unblockDetail: "Ihr werdet nicht wieder Freunde; du kannst eine neue Anfrage senden.",
  unblockNotBlocked: "Diese Person ist nicht mehr blockiert.",
  removeIgnored: "Entfernen",
  removeIgnoredPerson: (name: string) => `Anfrage von ${name} entfernen`,
  removeIgnoredTitle: "Diese Anfrage entfernen?",
  removeIgnoredDetail: (name: string) => `${name} kann später eine neue Anfrage senden.`,
  removeIgnoredGone: "Diese Anfrage wird nicht mehr ignoriert.",
  removeFriend: "Freund entfernen",
  removeFriendTitle: (name: string) => `${name} entfernen?`,
  removeFriendDetail:
    "Ihr seid danach keine Freunde mehr. Jeder von euch kann eine neue Anfrage senden.",
  removeFriendNotFriend: "Diese Person ist nicht mehr dein Freund.",
  relationshipError: (code: string) =>
    commandErrorMessage("de", code, "people.relationshipError"),
  /** The collections' designed empty states (THEME2): a short title, one true line. */
  emptyAcceptedTitle: "Noch keine Freunde",
  emptyAcceptedDetail: "Teile deinen Freundescode oder füge jemanden mit seinem hinzu.",
  /** Between your own code and the field for a friend's, on the empty friends list. */
  emptyAcceptedOr: "ODER",
  emptyPendingTitle: "Keine Anfragen",
  emptyPendingDetail: "Freundschaftsanfragen, die du sendest oder bekommst, warten hier.",
  emptyIgnoredTitle: "Keine ignorierten Anfragen",
  emptyIgnoredDetail: "Anfragen, die du ignorierst, warten hier, außer Sichtweite.",
  emptyBlockedTitle: "Keine blockierten Personen",
  emptyBlockedDetail: "Personen, die du blockierst, können dir keine Nachrichten oder Anfragen senden.",
  noSearchResults: "Keine passenden Personen in dieser Gruppe.",
  profileRequiredForRequest:
    "Lege ein Kontoprofil an, bevor du eine Freundschaftsanfrage sendest.",
  requestNotice: {
    queued: {
      title: "Anfrage noch nicht gesendet",
      detail: "Sie geht raus, sobald du online bist. Halte Yappers geöffnet.",
    },
    retry_later: {
      title: "Die Person kann gerade keine Anfragen annehmen",
      detail: "Yappers sendet deine später erneut.",
    },
  },
  sendRequest: "Anfrage senden",
  requestSent: "Anfrage gesendet",
  askForFriendCode: "Frag nach dem Freundescode",
  sendingRequest: "Wird gesendet…",
  preparingRequest: "Anfrage wird vorbereitet…",
  requestSources: {
    groupTitle: "Freundschaftsanfragen",
    withCode: "Personen mit meinem Code",
    withCodeDescription: "Jeder, dem du deinen Code, Link oder QR-Code gegeben hast.",
    fromSpaces: "Mitglieder gemeinsamer Spaces",
    fromSpacesDescription: "Jeder in einem deiner Spaces.",
    loadFailed: "Diese Einstellung konnte nicht gelesen werden.",
    saveFailed: "Diese Änderung wurde nicht gespeichert.",
  },
  aboutLabel: "Über mich",
  zoomPhoto: "Profilfoto vergrößern",
  identity: {
    fieldLabel: "Konto",
    copyCode: (code: string) => `Kontocode ${code}, vollständigen Code kopieren`,
    fullCode: "Vollständiger Code",
    copied: "Vollständiger Kontocode kopiert",
    copyFailed: "Der Kontocode konnte nicht kopiert werden",
    hintsLabel: "Was du weißt",
    friend: "Dein Freund",
    blocked: "Du hast die Person blockiert",
    ownLink: "Dein Einladungslink",
    memberLink: "Einladungslink von",
    unnamedLink: "Ein Einladungslink eines Mitglieds",
    sharedSpaces: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "Gemeinsamer Space" : "Gemeinsame Spaces";
    },
    bannedBefore: "Hier zuvor gesperrt",
    removedBefore: "Hier zuvor entfernt",
    noteLabel: "Notiz über die Person",
    notFriendLabel: (name: string) => `Anderes Konto — gleicher Name wie dein Freund ${name}`,
    sameNameMember: "Gleicher Name wie ein Mitglied hier",
  },
  contextEmpty: "Wähle eine Person, um ihr Profil hier zu sehen.",
  contactState: (state: ContactSnapshot["state"]): string => {
    switch (state) {
      case "restoring":
        return "Wartet auf Bestätigung";
      case "pending":
        return "Ausstehend";
      case "accepted":
        return "Freund";
      case "ignored":
        return "Ignoriert";
      case "blocked":
        return "Blockiert";
    }
  },
  error: (code: string): string => commandErrorMessage("de", code, "people.error"),
} as const;
