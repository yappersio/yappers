import { commandErrorMessage } from "../../commandErrors";
// The invite dialog (test round 1, wave 3, T41; two tabs since T69): the Friends tab that sends
// each friend their own invite as a message, the view that follows each person's invite, the
// summary it returns with, "Invites you sent", and the Link or code tab with the Space's own code.
// The words for a delivery say only what the app can prove: a message is "queued" once this device
// holds it and "delivered" once a device of theirs confirmed it; anything else is unknown.

import type { InviteSummary } from "../../../features/scopedSpaces/inviteFlow";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";
import type {
  SentInviteDelivery,
  SentInviteState,
} from "../../../features/scopedSpaces/sentInvites";



/** One friend the picker left out when Invite was pressed, and why. */
interface LeftOut {
  name: string;
  reason: "member" | "blocked" | "not_friend";
}

export const inviteFlowMessages = {
  title: "Personen einladen",
  sendingTitle: "Einladungen werden gesendet",
  description: (spaceName: string) => `Lade Personen zu ${spaceName} ein.`,
  sendingDescription: "Jede Person bekommt eine eigene Einladung als Nachricht.",

  // The two tabs.
  tabs: {
    label: "Möglichkeiten zum Einladen",
    friends: "Freunde",
    link: "Link oder Code",
  },

  // The Friends tab: one Invite per friend, which turns into that friend's own outcome.
  picker: {
    label: "Freunde zum Einladen",
    search: "Freunde suchen",
    clearSearch: "Suche leeren",
    noMatch: (query: string) => `Kein Freund passt zu „${query}“.`,
    optionCount: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 Freund" : `${count} Freunde`;
    },
    hint: "Jede Person bekommt eine eigene Einladung als Nachricht.",
    pickedCount: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 Person ausgewählt" : `${count} Personen ausgewählt`;
    },
    inviteSelected: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "Ausgewählte einladen" : `${count} ausgewählte einladen`;
    },
    inviteOne: "Einladen",
    inviteOneLabel: (name: string) => `${name} einladen`,
    sendingOne: (name: string) => `Einladung an ${name} wird gesendet…`,
    sentOne: "Gesendet",
    sentOneLabel: (name: string) => `Einladung an ${name} gesendet`,
    checking: "Es wird geprüft, wer bereits in diesem Space ist…",
    checkFailed: "Es konnte nicht geprüft werden, wer bereits in diesem Space ist.",
    checkRetry: "Erneut versuchen",
    noFriends: "Du hast noch keine Freunde zum Einladen. Füge Freunde unter Personen hinzu.",
    everyoneIn: "Alle deine Freunde sind bereits in diesem Space.",
    otherTab: "Link oder Code teilen",
    leftOut: (people: readonly LeftOut[]): string => {
      if (people.length === 1) {
        const { name, reason } = people[0];
        switch (reason) {
          case "member":
            return `${name} ist bereits in diesem Space, daher wurde keine Einladung gesendet.`;
          case "blocked":
            return `Du hast ${name} blockiert, daher wurde keine Einladung gesendet.`;
          case "not_friend":
            return `${name} ist nicht mehr dein Freund, daher wurde keine Einladung gesendet.`;
        }
      }
      return `${people.length} Personen wurden ausgelassen: Sie sind diesem Space beigetreten oder nicht mehr verfügbar.`;
    },
  },

  // The morphed view: one row per person.
  sending: {
    listLabel: "Fortschritt der Einladungen",
    statusLabel: (kind: "sending" | "queued" | "delivered" | "failed"): string => {
      switch (kind) {
        case "sending":
          return "Wird gesendet";
        case "queued":
          return "In der Warteschlange";
        case "delivered":
          return "Zugestellt";
        case "failed":
          return "Nicht gesendet";
      }
    },
    statusDetail: (kind: "sending" | "queued" | "delivered"): string => {
      switch (kind) {
        case "sending":
          return "Die Einladung wird gesendet…";
        case "queued":
          return "Sie kommt an, wenn die Person online geht.";
        case "delivered":
          return "Die Person hat die Einladung.";
      }
    },
    retry: "Erneut versuchen",
    retryLabel: (name: string) => `Einladung an ${name} erneut versuchen`,
    retryAll: "Fehlgeschlagene erneut versuchen",
    back: "Zurück",
    progress: (done: number, total: number) => `${done} von ${total} erledigt`,
    failure: (code: string): string => commandErrorMessage("de", code, "inviteFlow.failure"),
  },

  // What the picker says when a run ends, and the toast when it ended with the dialog closed.
  summary: (summary: InviteSummary): string => {
    const sent = summary.delivered + summary.queued;
    if (summary.failed > 0) {
      return `${sent} von ${summary.total} Einladungen gesendet, ${summary.failed} fehlgeschlagen. Tippe auf Einladen, um es erneut zu versuchen.`;
    }
    const plural = new Intl.PluralRules("de-DE").select(summary.total);
    if (summary.queued === 0) {
      return plural === "one" ? "Einladung zugestellt." : `${summary.total} Einladungen zugestellt.`;
    }
    if (summary.delivered === 0) {
      return plural === "one"
        ? "Einladung gesendet. Sie kommt an, wenn die Person online geht."
        : `${summary.total} Einladungen gesendet. Sie kommen an, wenn die Personen online gehen.`;
    }
    return `${summary.total} Einladungen gesendet: ${summary.delivered} zugestellt, ${summary.queued} unterwegs.`;
  },
  dismissSummary: "Verwerfen",
  toastTitle: (failed: number): string => (failed > 0 ? "Einige Einladungen gingen nicht raus" : "Einladungen gesendet"),

  // The Link or code tab: the Space's own code.
  share: {
    policyLoading: "Es wird geprüft, wen dieser Space hereinlässt…",
    preparing: "Ein Einladungscode wird erstellt…",
    retry: "Erneut versuchen",
    works: (remaining: Remaining, until: string): string => {
      const plural = new Intl.PluralRules("de-DE");
      switch (remaining.unit) {
        case "expired":
          return "Dieser Code ist abgelaufen.";
        case "minutes":
          return `Funktioniert noch ${remaining.count} ${plural.select(remaining.count) === "one" ? "Minute" : "Minuten"} (bis ${until}).`;
        case "hours":
          return `Funktioniert noch ${remaining.count} ${plural.select(remaining.count) === "one" ? "Stunde" : "Stunden"} (bis ${until}).`;
        case "days":
          return `Funktioniert noch ${remaining.count} ${plural.select(remaining.count) === "one" ? "Tag" : "Tage"} (bis ${until}).`;
      }
    },
    worksUntilRevoked: "Funktioniert, bis du ihn widerrufst.",
    thisSpace: "dieser Space",
    uses: (policy: "open" | "approval"): string =>
      policy === "open"
        ? "Jeder mit dem Code tritt sofort bei."
        : "Jeder mit dem Code kann um Beitritt bitten.",
    copyText: "Einladungstext kopieren",
    copied: "Kopiert",
    copyFailed: "Kopieren in die Zwischenablage nicht möglich.",
    copiedWithoutLink: "Kopiert, aber ohne den vollständigen Link.",
    invitation: (spaceName: string, code: string, joinLabel: string, link: string | null): string =>
      [
        `Komm zu ${spaceName} auf Yappers!`,
        `Öffne Yappers, wähle „${joinLabel}“ und füge diesen Code ein: ${code}`,
        ...(link === null ? [] : ["Lieber ein Link? Füge ihn an derselben Stelle ein:", link]),
      ].join("\n"),
    showLink: "Vollständiger Link",
    hideLink: "Vollständigen Link ausblenden",
    linkLabel: "Vollständiger Link",
    linkPreparing: "Der Link wird erstellt…",
    qr: (code: string) => `QR für ${code}`,
    revoke: "Code widerrufen",
    revokeTitle: "Diesen Einladungscode widerrufen?",
    revokeDetail: "Er lässt niemanden mehr beitreten. Du kannst einen neuen erstellen.",
    revokeConfirm: "Code widerrufen",
    revoked: "Code widerrufen.",
    newCode: "Neuer Code",
    expiredNotice: "Dieser Code ist abgelaufen.",
    shortCodeLabel: "Kurzcode",
    lookupCodeLabel: "YAPPERS-Code",
    shareLinkLabel: "Link",
    lifetimeLabel: "Kurzcode gilt",
    lifetime: (lifetime: "day" | "week" | "month" | "never"): string => {
      switch (lifetime) {
        case "day":
          return "1 Tag";
        case "week":
          return "7 Tage";
        case "month":
          return "30 Tage";
        case "never":
          return "Läuft nie ab";
      }
    },
    neverWarning: "Ein Code, der nie abläuft, kann mit der Zeit erraten oder weitergegeben werden.",
    neverTipLabel: "Warum ein Code ohne Ablauf riskanter ist",
    neverTip: "Ein Code, der nie abläuft, kann mit der Zeit erraten oder weitergegeben werden und so Spam-Beitrittsanfragen bringen. Du kannst ihn jederzeit erneuern, und mit Beitrittsfreigabe bleiben Fremde draußen.",
    approvalHint: "Schalte in den Space-Einstellungen die Beitrittsfreigabe ein, damit Fremde draußen bleiben.",
    rotate: "Code erneuern",
    rotateTitle: "Kurzcode erneuern?",
    rotateDetail: "Du bekommst einen neuen Kurzcode, und der alte funktioniert für neue Abfragen nicht mehr. Wer ihn schon benutzt hat, wird nur ausgeschlossen, wenn du den Code widerrufst (Code widerrufen). Der YAPPERS-Code und der vollständige Link funktionieren weiter.",
    rotateConfirm: "Code erneuern",
    lifetimeTitle: "Gültigkeit des Kurzcodes ändern?",
    lifetimeDetail: "Dadurch entsteht ein neuer Kurzcode, und der aktuelle funktioniert nicht mehr. Der YAPPERS-Code und der vollständige Link funktionieren weiter.",
    lifetimeConfirm: "Neuen Code erstellen",
    shortEnded: "Der Kurzcode ist abgelaufen. Der YAPPERS-Code und der Link funktionieren weiter.",
    newShortCode: "Neuer Kurzcode",
  },

  // Invites you sent, under the Friends tab.
  sent: {
    heading: "Von dir gesendete Einladungen",
    loading: "Deine gesendeten Einladungen werden gelesen…",
    none: "Für diesen Space wurden noch keine Einladungen gesendet.",
    unavailable: "Deine Einladungen können gerade nicht gelesen werden.",
    partial: "Einige Einladungen konnten nicht gelesen werden und fehlen möglicherweise.",
    partialMore: "Die bisher gelesenen Einladungen werden angezeigt. Ältere folgen vielleicht.",
    more: "Weitere suchen",
    someone: "Jemand",
    state: (state: SentInviteState): string => {
      switch (state) {
        case "available":
          return "Noch nicht verwendet.";
        case "used":
          return "Zum Beitreten verwendet.";
        case "revoked":
          return "Widerrufen.";
        case "expired":
          return "Abgelaufen.";
        case "unusable":
          return "Nicht mehr verwendbar.";
        case "held":
          return "Hier nicht wirksam.";
        case "unknown":
          return "Noch nicht geprüft.";
      }
    },
    delivery: (delivery: SentInviteDelivery): string => {
      switch (delivery) {
        case "sending":
          return "Nachricht wird gesendet…";
        case "queued":
          return "Nachricht auf diesem Gerät eingereiht.";
        case "delivered":
          return "Nachricht zugestellt.";
        case "failed":
          return "Nachricht nicht gesendet.";
        case "unknown":
          return "Zustellung unbekannt.";
      }
    },
    copy: "Code kopieren",
    copyLabel: (name: string) => `Code für ${name} kopieren`,
    copyLabelSomeone: "Code für eine Person kopieren",
    codeInvitation: (spaceName: string, code: string, joinLabel: string): string =>
      [
        `Komm zu ${spaceName} auf Yappers! Dieser Code ist nur für dich.`,
        `Öffne Yappers, wähle „${joinLabel}“ und gib ihn ein: ${code}`,
      ].join("\n"),
    revoke: "Widerrufen",
    revokeLabel: (name: string) => `Einladung für ${name} widerrufen`,
    revokeLabelSomeone: "Diese Einladung widerrufen",
    revokeTitle: (name: string) => `Einladung für ${name} widerrufen?`,
    revokeTitleSomeone: "Diese Einladung widerrufen?",
    revokeDetail:
      "Die Einladung und ihre Codes funktionieren nicht mehr.",
    revokeConfirm: "Einladung widerrufen",
  },
} as const;
