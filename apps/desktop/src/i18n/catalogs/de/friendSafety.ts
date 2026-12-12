export const friendSafetyMessages = {
  verify: "Sicherheitswörter prüfen",
  title: "Sicherheitswörter",
  tipLabel: "Was Sicherheitswörter prüfen",
  tip: (name: string) =>
    `Vergleiche beide Reihen mit sechs Wörtern mit ${name}. Wenn sie übereinstimmen, hat niemand seinen Kontoschlüssel ausgetauscht.`,
  yourWords: "Deine Wörter",
  friendWords: (name: string) => `Wörter von ${name}`,
  intro: (name: string) =>
    `Mit dieser freiwilligen Prüfung kannst du feststellen, ob du wirklich mit ${name} auf dem richtigen Gerät sprichst und niemand heimlich mitliest. Vergleicht beide Zeilen einmal persönlich, am Telefon oder per Videoanruf. Nutzt dafür nie diesen Chat. Nach der Bestätigung warnen wir dich, wenn sich der Schlüssel deines Gegenübers ändert.`,
  match: "Sie stimmen überein: als verifiziert markieren",
  mismatch: "Sie stimmen nicht überein",
  mismatchTitle: "Vertraue diesem Chat noch nicht",
  mismatchBody:
    "Die Wörter stimmen nicht überein. Jemand hat vielleicht seinen Kontoschlüssel ausgetauscht. Prüfe, wie du an den Code gekommen bist, und entferne den Freund, wenn du unsicher bist.",
  close: "Schließen",
  verified: "Verifiziert",
  verifiedBody: "Diese Wörter stimmten überein. Du kannst sie jederzeit erneut prüfen.",
  removeVerification: "Verifizierung entfernen",
  loading: "Sicherheitswörter werden gelesen…",
  loadFailed: "Die Sicherheitswörter konnten nicht gelesen werden.",
  saveFailed: "Diese Änderung wurde nicht gespeichert.",
};
