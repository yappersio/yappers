import { commandErrorMessage } from "../../commandErrors";
/**
 * The words for a short-code failure (plan slice FF1), or null for any other
 * code; People's and Spaces' error messages ask this first.
 */
export function shortCodeErrorMessage(code: string): string | null {
  return code.startsWith("code_") || ["own_friend_code", "space_codes_full", "member_friend_code_unavailable",
    "member_unreachable", "member_invite_timeout", "member_friend_requests_refused", "member_invite_busy",
    "short_code_failed"].includes(code)
    ? commandErrorMessage("de", code, "shortCodes.shortCodeErrorMessage") : null;
}

export const shortCodesMessages = {
  scanQr: "QR-Code scannen",
  scanFriendTitle: "Freundes-QR-Code scannen",
  scanSpaceTitle: "Space-QR-Code scannen",
  scanPairTitle: "Code des neuen Geräts scannen",
  scanJoinTitle: "Code auf deinem anderen Gerät scannen",
  scanHint: "Richte die Kamera auf den Code. Prüfe das Feld, bevor du bestätigst.",
  scanPermissionDenied: "Zum Scannen ist Kamerazugriff nötig. Erlaube ihn in den Android-App-Einstellungen oder füge den Code ein.",
  iosScanPermissionDenied: "Zum Scannen ist Kamerazugriff nötig. Erlaube ihn in den iOS-Einstellungen oder füge den Code ein.",
  scanTimeout: "Der Scanner wurde nach fünf Minuten geschlossen. Du kannst ihn wieder öffnen.",
  scanUnavailable: "Die Kamera konnte nicht scannen. Versuche es erneut oder füge den Code ein.",
  scanUnsupported: "Dieser QR-Code gehört nicht hierher. Scanne die richtige Art von Code.",
  friendCodeTitle: "Dein Freundescode",
  friendCodeDetail: "Jeder mit diesem Code kann dir eine Freundschaftsanfrage senden. Er ändert sich täglich.",
  friendCodePreparing: "Dein Freundescode wird vorbereitet…",
  friendCodeRetry: "Erneut versuchen",
  codeStepPreparing: "Dein Code wird vorbereitet…",
  codeStepPublishing: "Dein Code wird veröffentlicht…",
  codeSlow: "Das dauert länger als sonst. Prüf deine Verbindung.",
  connecting: "Verbindung zum Netzwerk…",
  friendCodeQrTitle: "Freundescode-QR",
  friendCodeQrDetail: "Dieser QR-Code läuft nicht ab. Teile ihn nur mit Personen, von denen du hören möchtest.",
  friendLinkLabel: "Freundeslink",
  fullInviteShow: "Vollständiger Link",
  fullInviteHide: "Vollständigen Link ausblenden",
  fullInviteDetail: "Funktioniert auch, wenn der Code nicht nachgeschlagen werden kann.",
  changeLink: "Link ändern",
  changeLinkTitle: "Deinen Freundeslink ändern?",
  changeLinkDetail:
    "Der alte Link und QR-Code funktionieren bald nicht mehr. Deine Freunde bleiben.",
  copyCode: "Code kopieren",
  copyLink: "Link kopieren",
  copied: "Kopiert",
  copyFailed: "Kopieren in die Zwischenablage nicht möglich.",
  showQr: "QR anzeigen",
  codeQr: (code: string) => `QR für ${code}`,
  changeCode: "Code ändern",
  changeCodeTitle: "Deinen Freundescode ändern?",
  changeCodeDetail:
    "Der alte Code funktioniert bald nicht mehr. Deine Freunde bleiben.",
  changeCodeConfirm: "Code ändern",
  friendFieldLabel: "Freundescode oder Einladung",
  friendFieldHint: "Ein Freundescode sieht aus wie 4XH2K-9MQ7R oder beginnt mit YAPPERS:. Eine lange Einladung funktioniert auch.",
  findPerson: "Suchen",
  previewQuestion: "Ist das die Person, die du erwartest?",
  messageFriend: "Nachricht senden",
  previewUnnamed: "Kein Name geteilt",
  friendFieldRequired: "Gib einen Freundescode ein oder füge eine Einladung ein.",
  wrongKindInFriendField: "Das ist ein Space-Code. Verwende ihn beim Beitreten mit Code oder Link.",
  spaceFieldLabel: "Einladungscode oder Link",
  spaceFieldHint: "Füge einen Kurzcode wie 4XH2K-9MQ7R, einen Code mit YAPPERS: am Anfang oder einen Beitrittslink ein.",
  wrongKindInSpaceField: "Das ist ein Freundescode. Verwende ihn unter Person hinzufügen.",
  memberRequestSent: (name: string) => `Freundschaftsanfrage an ${name} gesendet.`,
  memberRequestFailed: (name: string) => `Freundschaftsanfrage an ${name} konnte nicht gesendet werden`,
  dismiss: "Verwerfen",
} as const;
