// AutoMod-Regeln eines Space (2026-11-27): Linkfilter, Erwähnungslimit und Spam-Schwellen neben dem
// Wortfilter. Jede Mitglieds-App wendet dieselbe signierte Regel an; eine veränderte App kann
// Zurückgehaltenes weiterhin lesen.

export const autoModMessages = {
  section: {
    title: "AutoMod",
    lead: "Links, Massenerwähnungen und Spam zurückhalten oder blockieren.",
    honesty: "AutoMod läuft auf jedem Gerät der Mitglieder. Eine veränderte App kann Zurückgehaltenes weiterhin lesen.",
    loading: "AutoMod wird geladen",
    loadFailedTitle: "AutoMod konnte nicht geladen werden",
    noPermission: "AutoMod zu ändern braucht die Berechtigung Nachrichten moderieren.",

    linkTitle: "Links",
    linkLead: "Wähle, welche Links eine Nachricht tragen darf.",
    linkModeLabel: "Linkregel",
    modes: {
      off: "Aus",
      blockAll: "Alle Links blockieren",
      allow: "Nur gelistete Domains erlauben",
      block: "Gelistete Domains blockieren",
    },
    linkActionLabel: "Wenn ein Link die Regel bricht",
    actions: {
      hold: "Zur Prüfung zurückhalten",
      block: "Blockieren",
    },
    domainsLabel: "Erlaubte oder blockierte Domains",
    domainsHint: "example.com umfasst auch seine Subdomains. Höchstens 200.",
    domainsPlaceholder: "example.com",
    addDomain: "Domain hinzufügen",
    removeDomain: (domain: string): string => `${domain} entfernen`,
    noDomains: "Keine Domains gelistet.",
    domainProblem: "Gib eine Domain ein, keinen Link mit Pfad.",
    linkExemptRoleLabel: "Link-Ausnahme",
    linkExemptRoleHint: "Mitglieder dieser Rolle dürfen Links frei posten.",
    noRole: "Keine Rolle",

    mentionTitle: "Erwähnungen",
    mentionLead: "Begrenze, wie viele Personen oder Rollen eine Nachricht nennt.",
    mentionLimitLabel: "Höchstens Erwähnungen",
    mentionLimitHint: "0 schaltet die Regel aus. Mehr als das Limit braucht Nachrichten moderieren.",
    mentionLimitUnit: "Erwähnungen",

    repeatTitle: "Wiederholter Text",
    repeatLead: "Halte denselben Text zurück, der immer wieder gepostet wird.",
    repeatCountLabel: "Kopien",
    repeatCountHint: "Die dritte Kopie und später warten auf Prüfung.",
    repeatWindowLabel: "Innerhalb von",
    repeatWindowUnit: "Sekunden",

    rateTitle: "Nachrichtenrate",
    rateLead: "Halte Nachrichten eines Mitglieds über der Rate zurück.",
    rateCountLabel: "Nachrichten pro 10 Sekunden",
    rateCountHint: "Die Nachrichten darüber warten auf Prüfung.",

    exemptTitle: "Ausnahmen",
    exemptLead: "Eigentümer und Admins sind immer ausgenommen. Füge hier Rollen hinzu.",
    exemptRolesLabel: "Ausgenommene Rollen",
    exemptRolesHint: "Bis zu acht Rollen.",
    noExemptRoles: "Keine weiteren Rollen.",

    save: "AutoMod speichern",
    revert: "Änderungen verwerfen",
    saved: "AutoMod gespeichert.",
    nothingChanged: "Nichts geändert.",
    saveFailed: "AutoMod konnte nicht gespeichert werden.",
    changedElsewhereTitle: "AutoMod anderswo geändert",
    changedElsewhere: "Ein anderer Moderator hat Änderungen gespeichert. Lade neu, um sie zu sehen; deine gehen verloren.",
    reload: "Neu laden",
    limits: (domains: number, max: number, roles: number, maxRoles: number): string =>
      `${domains} von ${max} Domains. ${roles} von ${maxRoles} ausgenommenen Rollen.`,
  },
} as const;
