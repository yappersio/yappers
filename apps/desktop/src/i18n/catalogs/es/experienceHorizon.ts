// Catalog of the Horizon pack (design-system 4.4): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-horizon. Micro-labels are written in sentence case here and set in caps
// by their style (a name keeps its own language's casing).

export const experienceHorizonMessages = {
  header: {
    refreshing: "Actualizando",
    failed: "No se pudo actualizar",
  },
  peek: {
    channels: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} canal` : `${count} canales`;
    },
    unread: (count: number) => `${count} sin leer`,
    voiceHere: "Estás en voz aquí",
    owner: "Este Space es tuyo",
    here: "Estás aquí",
    travel: "Haz clic para viajar",
  },
  network: {
    /** The Network card's title in a call: "Voice with 4 peers". */
    voice: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one"
        ? `Voz con ${count} persona`
        : `Voz con ${count} personas`;
    },
    direct: (count: number) => `${count} directas`,
    relayed: (count: number) => `${count} por retransmisión`,
    connecting: (count: number) => `${count} conectando`,
    online: "En línea",
    starting: "Conectando",
    offline: "Sin conexión",
    error: "Error de red",
    notConfigured: "Sin configurar",
    devices: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} dispositivo` : `${count} dispositivos`;
    },
    thisDevice: "Solo este dispositivo",
    storage: "El almacenamiento necesita atención",
  },
  linkMap: {
    you: "Tú",
    more: (count: number) => `+${count} más`,
    pathDirect: "directa",
    pathRelayed: "por retransmisión",
    pathConnecting: "conectando",
    pathOnline: "en línea, sin enlace activo",
    yourDevice: "tu dispositivo",
  },
  portal: {
    members: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} miembro` : `${count} miembros`;
    },
    channels: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} canal` : `${count} canales`;
    },
  },
  home: {
    /** The artworks' names, set in caps on the hero with their coordinates. */
    /** Latitude and longitude with the degree sign: "41.01 N 28.98 E". */
    coordinates: (latitude: string, longitude: string) => `${latitude}\u00b0 N ${longitude}\u00b0 E`,
  },
} as const;
