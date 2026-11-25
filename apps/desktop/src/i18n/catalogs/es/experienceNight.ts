// Catalog of the Night Transit pack (design-system 4.2): the words its decor
// and portals overlay on art. Experience names stay in appearance. Owned by
// P2-night.

export const experienceNightMessages = {
  peek: {
    /** The hint on a station's peek (the mockup's "Click to travel"). */
    travel: "Haz clic para viajar",
  },
  /** The service card (`ContextCard`): the network state of this device as transit service. */
  service: {
    title: {
      good: "Conexión estable",
      delays: "Conexión lenta",
      suspended: "Sin conexión",
    },
    detail: {
      ready: "Tu conexión funciona bien.",
      storage: "El almacenamiento necesita atención; lo que hay aquí sigue siendo legible.",
      starting: "Conectando…",
      waiting_for_account: "Se conecta cuando tu cuenta esté abierta.",
      unconfigured: "La conexión no está configurada.",
      stopped: "La conexión se detuvo.",
      error: "La conexión encontró un error.",
    },
  },
  /** The link map (`LinkMap`): your terminus's sign and how each person is reached, for the list read aloud. */
  linkMap: {
    you: "Tú",
    pathDirect: "directa",
    pathRelayed: "por retransmisión",
    pathConnecting: "conectando",
    pathOnline: "en línea, sin enlace activo",
    yourDevice: "tu dispositivo",
  },
  /** The ring flight's caption. */
  portal: {
    kicker: "Llegando ahora",
    members: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} miembro` : `${count} miembros`;
    },
    channels: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} canal` : `${count} canales`;
    },
  },
} as const;
