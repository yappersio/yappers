// Catalog of the Pixel City pack (design-system 4.5): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-pixel. Sign labels are written in sentence case here and set in caps by
// their style (the name's own language decides the casing of names).

export const experiencePixelMessages = {
  skyline: {
    /** The crane's and the door's signs (their full labels come from the host). */
    create: "New",
    join: "Join",
  },
  place: {
    refreshing: "Refreshing",
    refreshFailed: "Couldn't refresh",
    retry: "Retry",
    /** "6 here now": members online. */
    hereNow: (count: string) => `${count} here now`,
    members: (count: number, shown: string) => `${shown} member${count === 1 ? "" : "s"}`,
  },
  peek: {
    channels: (count: number) => `${count} channel${count === 1 ? "" : "s"}`,
    unread: (count: number) => `${count} unread`,
    voice: "Voice live here",
    owner: "Owner",
  },
  linkMap: {
    you: "You",
    more: (count: number) => `+${count}`,
    /** How a peer in the list is reached, for assistive technology. */
    pathDirect: "direct",
    pathRelayed: "through a relay",
    pathConnecting: "connecting",
    pathOnline: "online, no live link",
    yourDevice: "your device",
  },
  building: {
    /** The Space menu's entry, in Pixel City only. */
    choose: "Choose building",
    title: (space: string) => `Building: ${space}`,
    description: "Pick this Space's building on your skyline.",
    automatic: "Automatic",
    use: "Use building",
    failed: "The building could not be saved on this device.",
    loadFailed: "Couldn't open the building picker.",
    names: {
      "lattice-tower": "Lattice tower",
      "round-tower": "Round tower",
      "clock-tower": "Clock tower",
      lighthouse: "Lighthouse",
      "radio-mast": "Radio mast",
      "suspension-bridge": "Suspension bridge",
      "ferris-wheel": "Ferris wheel",
      observatory: "Observatory",
      "wind-turbines": "Wind turbines",
      kiln: "Kiln",
      "water-tower": "Water tower",
      skyscraper: "Skyscraper",
      windmill: "Windmill",
      "tv-tower": "TV tower",
      "harbour-crane": "Harbour crane",
      "castle-keep": "Castle keep",
      "pagoda": "Pagoda",
      "domed-mosque": "Domed mosque",
      "cathedral": "Cathedral",
      "stadium": "Stadium",
      "dam": "Dam",
      "rocket-pad": "Rocket pad",
      "radio-telescope": "Radio telescope",
      "oil-rig": "Oil rig",
      "train-station": "Train station",
      "pyramid": "Pyramid",
      "aqueduct": "Aqueduct",
      "cable-car": "Cable car",
      "coastal-beacon": "Coastal beacon",
      "campsite": "Campsite",
    },
  },
  portal: {
    /** The travel card's kicker after the departing name: "TOKYO CREW -> ENTERING". */
    entering: "Entering",
    channels: (count: number) => `${count} channel${count === 1 ? "" : "s"}`,
    members: (count: number) => `${count} member${count === 1 ? "" : "s"}`,
  },
} as const;
