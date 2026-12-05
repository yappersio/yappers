import { commandErrorMessage } from "../../commandErrors";
/**
 * How a message's text shows (test round 1, wave 4): the markup, links, mentions, Space invitation
 * cards, link embeds and the line a reply quotes, and the Settings > Privacy group that governs
 * links and previews.
 */
export const messageBodyMessages = {
  unknownChannelChip: "#unbekannter-kanal",
  unknownChannelLabel: "Ein Kanal, den du nicht sehen kannst",
  markup: {
    spoilerHidden: "Spoiler, verborgen. Tippen zum Anzeigen.",
    codeLabel: (language: string | null) => (language === null ? "Code" : `Code, ${language}`),
    copyCode: "Code kopieren",
    codeCopied: "Kopiert",
    codeCopyFailed: "Der Code konnte nicht kopiert werden.",
  },

  // The question a link asks before it opens.
  link: {
    confirmTitle: "Diesen Link öffnen?",
    confirmDescription: "Öffnet in deinem Browser. Öffne nur Links, denen du vertraust.",
    confirmLabel: "Link öffnen",
    openFailed: "Der Link konnte nicht geöffnet werden.",
    asciiForm: (host: string) =>
      `Der Name enthält Buchstaben, die wie andere aussehen können. Browser sehen ihn als ${host}.`,
    credentials:
      "Die echte Seite ist der fette Teil nach dem „@“.",
    trustLabel: (host: string) => `Vertraue ${host}`,
    trustDescription:
      "Links zu dieser Seite öffnen ohne Nachfrage. Rückgängig unter Einstellungen > Privatsphäre.",
  },

  // A Space invitation link inside the text (the card under it says the rest).
  spaceLink: {
    label: "Space-Einladungslink",
  },

  // The card under a message that holds a Space invitation link.
  invite: {
    title: "Space-Einladung",
    sent: "Einladung gesendet",
    kind: (kind: "invite" | "join" | "code") =>
      kind === "invite" ? "Persönlicher Einladungslink" : kind === "join" ? "Space-Beitrittslink" : "Space-Code-Link",
    waiting: "Diese Einladung wird nachgeschlagen…",
    members: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return plural === "one" ? "1 Mitglied" : `${count} Mitglieder`;
    },
    online: (count: number) => `${count} online`,
    invitedBy: (name: string, kind: "invite" | "join" | "code") =>
      kind === "invite" ? `Eingeladen von ${name}` : `Geteilt von ${name}`,
    needsApproval: "Beitritt braucht eine Genehmigung",
    expires: (when: string) => `Läuft ab ${when}`,
    join: "Beitreten",
    open: "Öffnen",
    retry: "Erneut versuchen",
    loadPreview: "Vorschau laden",
    loadHint: "Privater Link. Lade seine Vorschau.",
    joinLabel: (name: string) => `${name} beitreten`,
    openLabel: (name: string) => `${name} öffnen`,
    member: "Du bist Mitglied",
    states: {
      expired: "Abgelaufen",
      revoked: "Widerrufen",
      notForYou: "Nicht für dich",
      invalid: "Ungültig",
      unreachable: "Nicht erreichbar",
      needsUpdate: "Braucht ein Update",
    },
    details: {
      expired: "Diese Einladung ist abgelaufen.",
      revoked: "Sie wurde zurückgezogen.",
      notForYou: "Sie wurde für jemand anderen erstellt.",
      invalid: "Das ist kein funktionierender Einladungslink.",
      unreachable: "Niemand war erreichbar, um ihn zu prüfen.",
      needsUpdate: "Das Gerät, das ihn geteilt hat, muss Yappers dafür aktualisieren.",
    },
  },

  // Press-to-play YouTube and provider embeds, and the sender's link preview card.
  embed: {
    playVideo: "Video abspielen",
    loadPlayer: "Spotify-Player laden",
    providerTitle: (provider: string) => `${provider}-Player`,
    providerPlayer: (provider: string) => `${provider}-Player`,
    twitchUnsupported: "Twitch kann hier nicht abgespielt werden. Öffne es in deinem Browser.",
    spotifyManualPlay: "Spotify verlangt nach dem Laden Play im eigenen Player.",
    stopVideo: "Stopp",
    openInBrowser: "Im Browser öffnen",
    openLink: (title: string) => `Öffne ${title}`,
  },

  // The line above a reply.
  reply: {
    deleted: "Die ursprüngliche Nachricht wurde gelöscht",
    missing: "Ursprüngliche Nachricht nicht verfügbar",
    attachment: "Anhang",
    noText: "Nachricht",
    quoteLabel: (author: string, excerpt: string) =>
      `Antwort an ${author}: ${excerpt}. Zur Nachricht.`,
    jumpFurther: "Diese Nachricht liegt weiter zurück.",
    keepLoading: "Weiter laden",
    jumpMissing: "Diese Nachricht ist nicht mehr hier.",
    jumpFailed: "Diese Nachricht konnte nicht geöffnet werden.",
    retry: "Erneut versuchen",
  },

  // Settings > Privacy: link previews and the sites whose links open without asking.
  settings: {
    groupTitle: "Linkvorschauen",
    groupDescription: "Vorschauen für Links, die du sendest und erhältst.",
    previews: "Linkvorschauen verwenden",
    previewsDescription: "Links, die du sendest, bekommen eine Vorschau, die über Yappers-Server erstellt wird: Die Seite sieht den Server, nie deine Adresse. Der Server sieht den Link, wenn du ihn sendest. Wer die Nachricht liest, kontaktiert die Seite nie. Du siehst auch die Vorschauen, die andere senden.",
    previewsPrivate: "Im privaten Modus werden keine Vorschauen für deine Links erstellt. Die von anderen siehst du weiterhin.",
    previewsUnavailable: "Linkvorschau-Einstellungen konnten nicht gelesen werden.",
    previewsSaveFailed: (code: string): string => commandErrorMessage("de", code),
    trustedTitle: "Vertrauenswürdige Seiten",
    trustedDescription: "Links zu diesen Seiten öffnen ohne Nachfrage.",
    trustedEmpty: "Noch keine vertrauenswürdigen Seiten. Wähle „Vertrauen“, wenn ein Link zum Öffnen fragt.",
    untrust: (host: string) => `Nicht mehr vertrauen: ${host}`,
    untrustConfirmTitle: (host: string) => `${host} nicht mehr vertrauen?`,
    untrustConfirmDescription: "Links zu dieser Seite fragen auf diesem Gerät vor dem Öffnen nach.",
    untrustConfirmAction: "Nicht mehr vertrauen",
  },
} as const;
