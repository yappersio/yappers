// Presence and typing (test round 1, T29d and T29e): the typing line above a
// Space channel's composer, and this device's two choices in Settings >
// Privacy. Both choices apply to this device only (ADR 0055 decisions 64 and
// 67), which the words say wherever they could be read the other way.

export const presenceMessages = {
  /**
   * The typing line is assembled around the names, which it draws bold:
   * `<name>` + `one`, `<name>` + `and` + `<name>` + `two`, or `<name>` + `comma` + `<name>` + `and` +
   * `<name>` + `two`; more than three typers are not named.
   */
  typing: {
    one: " écrit…",
    comma: ", ",
    and: " et ",
    two: " écrivent…",
    several: "Plusieurs personnes écrivent…",
  },
  settings: {
    groupTitle: "Présence et saisie",
    groupDescription: "Uniquement cet appareil.",
    shareStatus: "Afficher quand je suis en ligne",
    shareStatusDescription:
      "Les membres des Spaces voient quand tu es en ligne et ta dernière activité.",
    typingIndicators: "Indicateurs de saisie",
    typingIndicatorsDescription:
      "Vois quand les autres écrivent, et laisse-les te voir.",
    hiddenNote:
      "Les personnes connectées directement peuvent quand même voir que tu es en ligne.",
    loadFailedTitle: "Impossible de charger ces réglages",
    loadFailed: "Impossible de lire les réglages de présence de cet appareil.",
    saveFailedTitle: "Ce changement n'a pas été enregistré",
    saveFailedApplied: "Il s'applique jusqu'au redémarrage de Yappers.",
    saveFailedUnchanged: "Rien n'a été modifié.",
    saveFailedUnknown: "Ces interrupteurs peuvent être périmés. Rouvre cette page.",
  },
} as const;
