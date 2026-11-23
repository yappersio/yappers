// Catalog of the Pixel City pack (design-system 4.5): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-pixel. Sign labels are written in sentence case here and set in caps by
// their style (the name's own language decides the casing of names).

export const experiencePixelMessages = {
  skyline: {
    /** The crane's and the door's signs (their full labels come from the host). */
    create: "Nuevo",
    join: "Unirse",
  },
  place: {
    refreshing: "Actualizando",
    refreshFailed: "No se pudo actualizar",
    retry: "Reintentar",
    /** "6 here now": members online. */
    hereNow: (count: string) => `${count} aquí ahora`,
    members: (count: number, shown: string) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${shown} miembro` : `${shown} miembros`;
    },
  },
  peek: {
    channels: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} canal` : `${count} canales`;
    },
    unread: (count: number) => `${count} sin leer`,
    voice: "Voz en directo aquí",
    owner: "Propietario",
  },
  linkMap: {
    you: "Tú",
    more: (count: number) => `+${count}`,
    /** How a peer in the list is reached, for assistive technology. */
    pathDirect: "directa",
    pathRelayed: "por retransmisión",
    pathConnecting: "conectando",
    pathOnline: "en línea, sin enlace activo",
    yourDevice: "tu dispositivo",
  },
  building: {
    /** The Space menu's entry, in Pixel City only. */
    choose: "Elegir edificio",
    title: (space: string) => `Edificio: ${space}`,
    description: "Elige el edificio de este Space en tu horizonte.",
    automatic: "Automático",
    use: "Usar edificio",
    failed: "No se pudo guardar el edificio en este dispositivo.",
    loadFailed: "No se pudo abrir el selector de edificios.",
    names: {
      "lattice-tower": "Torre de celosía",
      "round-tower": "Torre redonda",
      "clock-tower": "Torre del reloj",
      lighthouse: "Faro",
      "radio-mast": "Mástil de radio",
      "suspension-bridge": "Puente colgante",
      "ferris-wheel": "Noria",
      observatory: "Observatorio",
      "wind-turbines": "Aerogeneradores",
      kiln: "Horno",
      "water-tower": "Torre de agua",
      skyscraper: "Rascacielos",
      windmill: "Molino",
      "tv-tower": "Torre de TV",
      "harbour-crane": "Grúa portuaria",
      "castle-keep": "Torre del homenaje",
      "library": "Biblioteca",
      "market-hall": "Mercado",
      "ferry": "Transbordador",
      "stadium": "Estadio",
      "dam": "Presa",
      "rocket-pad": "Plataforma de lanzamiento",
      "radio-telescope": "Radiotelescopio",
      "oil-rig": "Plataforma petrolífera",
      "train-station": "Estación de tren",
      "pyramid": "Pirámide",
      "aqueduct": "Acueducto",
      "cable-car": "Teleférico",
      "coastal-beacon": "Faro costero",
      "campsite": "Campamento",
    },
  },
  portal: {
    /** The travel card's kicker after the departing name: "TOKYO CREW -> ENTERING". */
    entering: "Entrando",
    channels: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} canal` : `${count} canales`;
    },
    members: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} miembro` : `${count} miembros`;
    },
  },
} as const;
