// Catalog of Spaces management (design-system 10.4 to 10.7): members, roles,
// moderation, invites, Space and channel settings. New and moved keys only;
// the old ones stay in scopedSpaces until P3-z. Owned by P4.

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const spaceAdminMessages = {
  moderationLog: {
    title: "Moderationsprotokoll",
    description: "Moderationsaktionen, die auf diesem Gerät gesehen wurden.",
    refresh: "Aktualisieren",
    loading: "Lokale Einträge werden gelesen…",
    unavailable: "Du kannst den Moderationsverlauf nicht sehen.",
    failed: "Der Moderationsverlauf konnte nicht gelesen werden.",
    emptyPage: "Keine sichtbaren Einträge auf dieser Seite.",
    partial: "Nur ein Teil des Verlaufs wird angezeigt. Es kann mehr geben.",
    stale: "Neue Einträge sind möglicherweise eingetroffen. Aktualisiere, um neu zu beginnen.",
    next: "Nächste Einträge",
    captured: "Auf diesem Gerät gelesen",
    authorTime: "Vom Autor angegebene Zeit",
    account: "Konto",
    targetAccount: "Zielkonto",
    channel: "Kanal",
    targetRecord: "Ziel-Datensatz-ID",
    role: "Rolle",
    record: "Datensatz-ID",
    statuses: {
      effective: "Wirksam",
      without_effect: "Ohne Wirkung",
      held: "Zurückgehalten"
    },
    reasons: {
      rules_without_effect: "Die aktuellen Regeln geben diesem Eintrag keine Wirkung.",
      awaiting_evidence: "Zurückgehalten, bis fehlende Angaben eintreffen.",
      invalid_target: "Das Ziel erfüllt die Regeln dieser Aktion nicht."
    },
    void: "Rückgängig",
    voidTitle: "Diese Änderung rückgängig machen?",
    voidDetail: "Alles, was diese Änderung genommen hat, kommt für alle Mitglieder zurück, als wäre sie nie passiert.",
    voidConfirm: "Änderung rückgängig machen",
    actions: {
      message_deleted: "Nachricht gelöscht",
      member_kicked: "Mitglied entfernt",
      member_banned: "Mitglied gesperrt",
      member_unbanned: "Mitglied entsperrt",
      space_updated: "Space-Einstellungen geändert",
      space_archived: "Space-Archiv geändert",
      channel_created: "Kanal erstellt",
      channel_updated: "Kanaleinstellungen geändert",
      channel_archived: "Kanalarchiv geändert",
      channel_access_changed: "Kanalzugriff geändert",
      category_created: "Kategorie erstellt",
      category_updated: "Kategorie geändert",
      category_archived: "Kategoriearchiv geändert",
      role_created: "Rolle erstellt",
      role_updated: "Rolle geändert",
      role_deleted: "Rolle gelöscht",
      role_assigned: "Rolle zugewiesen",
      role_unassigned: "Rolle entzogen",
      admin_appointed: "Admin ernannt",
      admin_removed: "Admin entfernt",
      ownership_offered: "Eigentumsangebot",
      ownership_accepted: "Eigentum übernommen",
      ownership_offer_closed: "Eigentumsangebot geschlossen",
      word_filter_changed: "Wortfilter geändert",
      member_purged: "Nachrichten eines Mitglieds gelöscht",
      content_pruned: "Alte Nachrichten gelöscht",
      slow_mode_set: "Slow-Modus geändert",
      new_member_wait_set: "Wartezeit für neue Mitglieder geändert",
      sound_added: "Sound hinzugefügt",
      sound_updated: "Sound geändert",
      sound_removed: "Sound entfernt",
      permissions_changed: "Berechtigungsänderung",
      loss_voided: "Vom Besitzer rückgängig gemacht",
      member_timed_out: "Mitglieder-Timeout",
      member_timeout_lifted: "Timeout aufgehoben",
      space_locked_down: "Lockdown-Änderung",
      join_guard_set: "Änderung des Beitrittslimits",
      onboarding_set: "Änderung des Onboardings",
      onboarding_disabled: "Onboarding ausgeschaltet",
      unknown: "Änderung"
    },
    timedOutUntil: (until: string) => `Timeout bis ${until}`,
    joinGuardLine: (joins: number, minutes: number) =>
      joins === 0 ? "Beitrittslimit aus" : `Höchstens ${joins} Beitritte pro ${minutes} Minuten`,
    count: (count: number) => `${count} Einträge auf dieser Seite`,
  },
  // Members panel: titles and counts, in each concept's words.
  membersTitle: "Mitglieder",
  hereNowTitle: "Jetzt hier",
  peersTitle: "Verbindungen",
  spaceKicker: "Space",
  membersCount: (total: number) => {
    const plural = new Intl.PluralRules("de-DE").select(total);
    return plural === "one" ? "1 Mitglied" : `${total} Mitglieder`;
  },
  totalCount: (total: number) => `${total} insgesamt`,
  onlineOf: (online: number, total: number) => `${online} von ${total}`,
  onlineAndTotal: (online: number, total: number) => `${online} online · ${total} insgesamt`,
  ofTotalOnline: (total: number) => `von ${total} online`,
  onlineCaps: "Online",
  membersCaps: "Mitglieder",
  sections: {
    all: "Mitglieder",
    online: "Online",
    hereNow: "Jetzt hier",
    away: "Abwesend",
    offline: "Offline",
    direct: "Direkt",
    relayed: "Über Relay",
    reachable: "Online",
  },
  // Rows: what presence proved, and this device's path.
  you: "Du",
  youSuffix: "(du)",
  youTag: "Du",
  ownStatusHidden: "Status verborgen",
  online: "Online",
  offline: "Offline",
  lastSeen: (ago: string) => `Zuletzt gesehen ${ago}`,
  lastSeenNow: "Gerade eben gesehen",
  lastSeenNowShort: "jetzt",
  pathDirect: "direkt",
  pathRelayed: "über Relay",
  linkDirect: "Direkt",
  linkRelay: "Relay",
  rtt: (ms: number) => `${ms} ms`,
  // Finding a member (Aperture).
  findMember: "Mitglied finden",
  findClose: "Suchen beenden",
  findClear: "Leeren",
  findPlaceholder: "Name",
  findNone: "Kein Mitglied hat diesen Namen.",
  onlyYou: "Nur du bist hier. Lade Leute über das Space-Menü ein.",
  moderationUnavailable: "Mitgliederaktionen sind nicht verfügbar",
  // Feet.
  offlineCount: (count: number) => `${count} offline`,
  offlineReach: "Nachrichten erreichen sie, wenn sie zurück sind",
  showAll: (total: number) => {
    const plural = new Intl.PluralRules("de-DE").select(total);
    return plural === "one" ? "Zeige das einzige Mitglied" : `Zeige alle ${total} Mitglieder`;
  },
  showHereNow: "Zeige, wer hier ist",
  botsCount: (count: number) => (count === 1 ? "1 Bot" : `${count} Bots`),
  membersBreakdown: (total: number, people: number, bots: number) => {
    const plural = new Intl.PluralRules("de-DE");
    const members = plural.select(total) === "one" ? "1 Mitglied" : `${total} Mitglieder`;
    const persons = plural.select(people) === "one" ? "1 Person" : `${people} Personen`;
    return `${members} (${persons} · ${bots === 1 ? "1 Bot" : `${bots} Bots`})`;
  },
  spaceIdLabel: "Space-ID",
  linkedPeers: (count: number) => {
    if (count === 0) return "Gerade keine aktiven Verbindungen";
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "Mit 1 Person verbunden" : `Mit ${count} Personen verbunden`;
  },
  directCount: (count: number) => `${count} direkt`,
  relayedCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 über Relay" : `${count} über Relay`;
  },
  shelfNote: (direct: number, relayed: number) =>
    `${direct} direkt, ${relayed} über Relay.`,
  waitingForPeers: "Warten auf Mitglieder.",
  waitingForPeersDetail: (space: string) =>
    space.length > 0 ? `${space} ist gerade nicht erreichbar.` : "Gerade ist niemand erreichbar.",
  // Moderation.
  banTypePrompt: (name: string) => `Tippe ${name} ein, um die Person zu sperren.`,
  // Space settings.
  sectionTitles: {
    space: "Space",
    categories: "Kategorien",
    joining: "Beitritt",
    requests: "Beitrittsanfragen",
    history: "Verlauf",
    expressions: "Emoji und Sticker",
    roles: "Rollen",
    moderation: "Moderation",
    safety: "Sicherheit",
    members: "Mitglieder",
    sounds: "Sounds",
    onboarding: "Willkommen",
  },
  // Space settings > Members: who owns the Space, and the owner's transfer.
  ownerLabel: "Eigentümer",
  membersLoading: "Mitglieder werden geladen…",
  transferLabel: "Neuer Eigentümer",
  transferHint: "Du bestätigst zweimal, bevor sich etwas ändert.",
  transferPickRequired: "Wähle ein Mitglied aus der Liste.",
  offerNobody: "Es ist niemand anderes in diesem Space, dem du es anbieten könntest.",
  backdropLabel: "Hintergrund",
  backdropHint: "Nur auf diesem Gerät.",
  removeAvatarTitle: "Das Space-Symbol entfernen?",
  removeAvatarDetail: "Alle sehen stattdessen die erzeugte Kunst des Space.",
  categoriesCount: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Kategorie" : `${count} Kategorien`;
  },
  renameCategoryTitle: "Kategoriename",
  renameCategoryAction: (name: string) => `Benenne ${name} um`,
  archiveCategoryAction: (name: string) => `${name} archivieren`,
  archiveCategoryTitle: (name: string) => `Kategorie ${name} archivieren?`,
  archiveCategoryDetail: "Die Kategorie verschwindet für alle. Die Kanäle und Nachrichten darin bleiben.",
  joinPolicyDescription: (policy: ScopedJoinPolicy) => {
    switch (policy) {
      case "invite_only":
        return "Nur Personen, die du namentlich einlädst, können beitreten.";
      case "approval":
        return "Jeder mit dem Beitrittslink kann fragen; du genehmigst jede Anfrage.";
      case "open":
        return "Jeder mit dem Beitrittslink tritt sofort bei.";
    }
  },
  joinLinkLabel: "Beitrittslink",
  // Channel settings.
  granteeKinds: { everyone: "alle", role: "Rolle", member: "Mitglied" },
} as const;
