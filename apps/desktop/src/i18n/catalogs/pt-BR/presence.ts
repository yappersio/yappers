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
    one: " está digitando…",
    comma: ", ",
    and: " e ",
    two: " estão digitando…",
    several: "Várias pessoas estão digitando…",
  },
  settings: {
    groupTitle: "Presença e digitação",
    groupDescription: "Somente este dispositivo.",
    shareStatus: "Mostrar quando eu estiver on-line",
    shareStatusDescription:
      "Membros do Space veem quando você está on-line e quando foi visto pela última vez.",
    typingIndicators: "Indicadores de digitação",
    typingIndicatorsDescription:
      "Veja quando os outros digitam e deixe que vejam você.",
    hiddenNote:
      "Pessoas conectadas diretamente ainda podem perceber que você está on-line.",
    loadFailedTitle: "Não foi possível carregar estas configurações",
    loadFailed: "Não foi possível ler as configurações de presença deste dispositivo.",
    saveFailedTitle: "Essa mudança não foi salva",
    saveFailedApplied: "Ela vale até o Yappers reiniciar.",
    saveFailedUnchanged: "Nada foi alterado.",
    saveFailedUnknown: "Estes controles podem estar desatualizados. Abra esta página de novo.",
  },
} as const;
