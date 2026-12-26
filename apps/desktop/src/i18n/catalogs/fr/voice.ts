import { commandErrorMessage } from "../../commandErrors";
// Catalog for Space voice (plan 7.11, design-system 10.3): voice channels
// and their participants in the channel list, the voice stage (header,
// tiles, stage bar, not joined and empty), the voice session in the context
// column, the voice panel in the nav footer, the device and push-to-talk
// controls shared by the settings popover and the settings page's voice
// section, the media-error notices with what to do about each, the menu of a
// participant (volume, Mute for me) and the voice section's AI noise
// suppression and microphone test. Command refusals keep
// `scopedSpaces.errorMessage`, which covers `scoped_audio_unavailable` with
// the other closed scoped codes.

import type {
  ScopedVoiceCallNotice,
  ScopedVoiceMediaError,
} from "../../../bridge/scopedVoiceBridge";

export const voiceMessages = {
  joinWithCamera: "Rejoindre avec la caméra",
  joinVideo: "Rejoindre l'appel vidéo",
  previousCameras: "Précédentes",
  nextCameras: "Suivantes",
  cameraPage: (page: number, pages: number) => `${page} / ${pages}`,
  cameraFocus: (name: string) => `Agrandir la caméra de ${name}`,
  cameraUnfocus: (name: string) => `Réduire la caméra de ${name}`,
  callPeople: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} personne dans cet appel` : `${count} personnes dans cet appel`;
  },

  // Channel list.
  joinChannel: (name: string) => `Rejoindre le salon vocal ${name}`,
  connectedChannel: (name: string) => `Salon vocal ${name}, connecté`,
  joiningChannel: (name: string) => `Connexion au salon vocal ${name}\u2026`,
  participantsLabel: (name: string) => `Dans ${name}`,
  channelActions: (name: string) => `Actions pour ${name}`,
  countIn: "dans",
  joinHint: "Rejoindre",
  you: "Toi",
  youSuffix: "(toi)",
  youTag: "Toi",
  speaking: "Parle",
  muted: "Micro coupé",
  /** A card's state chip, where the room is one compact line. */
  mutedShort: "Micro coupé",
  deafened: "Son coupé",
  cameraOn: "Caméra activée",
  listening: "À l'écoute",
  linkConnecting: "Connexion\u2026",
  connectionLostReconnecting: "Connexion perdue, reconnexion…",
  linkReconnecting: "Reconnexion\u2026",
  // A participant the local account blocked (plan slice S40): still in the channel, never played.
  blocked: "Bloqué",
  blockedHint: "Tu as bloqué cette personne, tu ne l'entends donc pas.",

  // Voice stage.
  stageMeta: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return `Vocal \u00b7 ${count} ${plural === "one" ? "connecté" : "connectés"}`;
  },
  // Before this device joins, the count is who is there, never a connection of its own.
  stageMetaHere: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `Vocal \u00b7 ${count} personne ici` : `Vocal \u00b7 ${count} personnes ici`;
  },
  // The call stage's tiles and cards (M6).
  screenOf: (name: string) => `L'écran de ${name}`,
  watch: "Regarder",
  switchStream: "Changer",
  ownScreen: "Tu partages ton écran",
  screenPaused: "Vidéo en pause pour garder l'appel fluide",
  cannotPlay: "Cet appareil ne peut pas lire cette vidéo",
  streamerFull: "La connexion de la personne qui diffuse ne peut pas accueillir plus de spectateurs pour l'instant. Nouvel essai…",
  shownInCallPanel: "Affiché dans le panneau d'appel",
  statsTitle: "Stats du flux",
  statsReceived: (fps: number) => `Reçues : ${fps} fps`,
  statsDecoded: (fps: number) => `Décodées : ${fps} fps`,
  statsDelay: (ms: number) => `Délai : environ ${ms} ms`,
  statsDelayUnknown: "Délai : non mesuré",
  statsFrozen: (count: number, seconds: number) =>
    count === 0 ? "Figées : jamais" : `Figées : ${count} fois, ${seconds} s`,
  statsPathUnknown: "Chemin : non mesuré",
  live: "Live",
  liveFor: (minutes: number) => {
    if (minutes === 0) return "En direct depuis moins d'une minute";
    const plural = new Intl.PluralRules("fr-FR").select(minutes);
    return plural === "one" ? "En direct depuis 1 minute" : `En direct depuis ${minutes} minutes`;
  },
  inCallFor: (minutes: number) => {
    if (minutes === 0) return "Dans l'appel depuis moins d'une minute";
    const plural = new Intl.PluralRules("fr-FR").select(minutes);
    return plural === "one" ? "Dans l'appel depuis 1 minute" : `Dans l'appel depuis ${minutes} minutes`;
  },
  stageMetaLoading: "Vocal",
  kickerVoice: "Vocal",
  participantsError: "Impossible de charger qui est dans ce salon.",
  rttShort: (ms: number) => `${ms} ms`,
  pathSelf: "Cet appareil",
  pathDirect: "Direct",
  pathDirectRtt: (ms: number) => `Direct \u00b7 ${ms} ms`,
  pathRelayed: "Via un relais",
  pathRelayedRtt: (ms: number) => `Via un relais \u00b7 ${ms} ms`,
  pathRelayShort: "Relais",
  viaRelay: "Via relais",
  emptyTitle: "Personne n'est encore là.",
  emptyDescription: "Rejoins pour commencer.",
  joinVoice: "Rejoindre le vocal",
  callControls: "Commandes d'appel",
  leaveShort: "Quitter",

  // Voice session (context column).
  sessionTitle: "Session vocale",
  sessionPeople: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} personne` : `${count} personnes`;
  },
  linksTitle: "Liens",
  connectedOf: (linked: number, total: number) => `${linked}/${total}`,
  connectedWord: "connectés",
  perPeerHeading: "Par personne",
  yourAudioHeading: "Ton audio",
  latencyKey: "Latence",
  nodeLabel: (code: string) => `Nœud ${code}`,
  connectionHeading: "Connexion",
  audioHeading: "Audio",
  joinedAt: (time: string) => `Arrivé ${time}`,


  // Voice panel.
  panelLabel: "Vocal",
  connected: "Vocal connecté",
  joining: "Connexion\u2026",
  connectedNoAudio: "Connecté sans audio",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  placeSeparator: " / ",
  openStage: (place: string) => `${place}. Ouvrir la scène vocale`,
  pttShort: "PTT",
  pingLabel: (ms: number) => `Aller-retour le plus lent dans cet appel : ${ms} ms`,
  pingHint: "Le délai le plus lent vers quelqu'un dans cet appel.",
  mute: "Couper le micro",
  deafen: "Couper le son",
  settings: "Réglages vocaux",
  closeSettings: "Fermer les réglages vocaux",
  pushToTalkHint: (key: string) => `Appuyer pour parler : maintiens ${key}`,
  transmitting: "Émission",
  retryMedia: "Réessayer",
  openSettings: "Ouvrir les réglages",
  // Large calls (P-VOICE-FORWARDERS).
  relayingFor: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `Relais audio pour ${count} personne` : `Relais audio pour ${count} personnes`;
  },
  tryAnotherRoute: "Essayer un autre chemin",
  callNotice: (notice: ScopedVoiceCallNotice): string => {
    switch (notice) {
      case "full":
        return "Cet appel est plein (75 personnes).";
      case "full_capacity":
        return "Cet appel ne peut pas accueillir plus de personnes pour l'instant.";
      case "needs_update":
        return "Quelqu'un ici doit mettre à jour Yappers avant que d'autres puissent rejoindre.";
      case "struggling":
        return "Ta connexion peine : tu entends moins de personnes à la fois.";
      case "reconnecting":
        return "Reconnexion de l'audio\u2026";
      case "links_down":
        return "Reconnexion\u2026";
      case "connection_lost":
        return "Appel terminé : connexion perdue";
    }
  },
  mediaError: (code: ScopedVoiceMediaError): string => commandErrorMessage("fr", code, "voice.mediaError"),
  actionError: (code: string): string => commandErrorMessage("fr", code, "voice.actionError"),

  // Devices and push-to-talk (settings popover and settings section).
  inputDevice: "Périphérique d'entrée",
  outputDevice: "Périphérique de sortie",
  cameraDevice: "Caméra",
  systemDefault: "Par défaut du système",
  systemDefaultIs: (name: string) => `Par défaut du système · ${name}`,
  systemDefaultNoMicrophone: "Par défaut du système · aucun micro",
  noMicrophone: "Aucun micro",
  defaultDevice: (name: string) => `${name} (par défaut)`,
  unnamedDevice: "Périphérique sans nom",
  unavailableDevice: "Périphérique indisponible",
  unavailableDeviceHint: "Ce périphérique n'est pas connecté. Choisis-en un autre.",
  devicesLoading: "Chargement des périphériques audio\u2026",
  devicesUnavailable: "Liste des périphériques audio indisponible",
  inputMode: "Mode d'entrée",
  voiceActivity: "Activité vocale",
  pushToTalk: "Appuyer pour parler",
  pushToTalkKey: "Touche d'appui pour parler",
  pushToTalkKeyHint: "Appuie sur le bouton, puis sur la touche à maintenir pendant que tu parles.",
  pushToTalkOff: "Choisis Appuyer pour parler pour utiliser une touche.",
  recordKey: "Choisir une touche",
  recordingKey: "Appuie sur une touche\u2026 (Échap annule)",
  clearKey: "Effacer",
  globalShortcut: "Fonctionne aussi dans les autres applis",
  globalShortcutHint: "Les autres applis ne reçoivent pas cette touche pendant qu'elle est utilisée.",
  globalShortcutActive: "Fonctionne dans toutes les applis pendant que tu es dans un salon vocal.",
  globalShortcutFailed: (key: string) =>
    `${key} n'a pas pu être défini pour toutes les applis ; elle ne fonctionne que dans Yappers. Choisis une autre touche.`,
  modifierCtrl: "Ctrl",
  modifierAlt: "Alt",
  modifierShift: "Maj",
  modifierMeta: "Win",
  keyName: (code: string, fallback: string): string => {
    switch (code) {
      case "Space":
        return "Espace";
      case "Enter":
      case "NumpadEnter":
        return "Entrée";
      case "Tab":
        return "Tab";
      case "Backspace":
        return "Retour arrière";
      case "CapsLock":
        return "Verr. maj.";
      case "Insert":
        return "Inser";
      case "Delete":
        return "Suppr";
      case "Home":
        return "Origine";
      case "End":
        return "Fin";
      case "PageUp":
        return "Page préc.";
      case "PageDown":
        return "Page suiv.";
      case "ArrowUp":
        return "Flèche haut";
      case "ArrowDown":
        return "Flèche bas";
      case "ArrowLeft":
        return "Flèche gauche";
      case "ArrowRight":
        return "Flèche droite";
      default:
        return fallback;
    }
  },

  // Per-person volume (test round 1, T12): the menu of a voice participant. Kept on this device
  // only; the other person is never told.
  participantActions: (name: string) => `Actions pour ${name}`,
  viewProfile: "Voir le profil",
  participantVolume: "Volume",
  participantVolumeValue: (percent: number) => `${percent}%`,
  muteForMe: "Couper pour moi",
  unmuteForMe: "Rétablir pour moi",
  mutedForMe: "Coupé pour toi",
  volumeNotKept: "Ce volume s'applique maintenant, mais n'a pas pu être enregistré sur cet appareil.",
  volumeRefused: "Le volume n'a pas pu être changé.",

  // AI noise suppression and the microphone test (test round 1, T17 and T27), in the voice settings.
  aiNoiseSuppression: "Suppression du bruit par IA",
  aiNoiseSuppressionHint:
    "Supprime les bruits du clavier, du ventilateur et les autres, sur cet appareil.",
  systemEcho: "Retirer le son des autres applis",
  systemEchoHint:
    "La musique et les vidéos de cet ordinateur ne passent plus par ton micro. Un Mac demande l'autorisation une fois.",
  micTestTitle: "Test du micro",
  micTestDescription:
    "Parle pour vérifier ton micro. Rien n'est envoyé.",
  micLevel: "Niveau d'entrée",
  micTestStarting: "Démarrage du micro…",
  micTestListening: "Écoute de ton micro.",
  micTestInCall: "Tu es en appel ; le niveau mesure ton micro d'appel.",
  micTestMuted: "Ton micro est coupé dans l'appel ; rien n'est envoyé.",
  micTestFailed: "Le test du micro n'a pas pu utiliser tes périphériques.",
  inputSensitivity: "Sensibilité d'entrée",
  inputSensitivityHint:
    "Les sons sous la ligne ne sont pas envoyés. Désactivée, la sensibilité laisse tout passer.",
  sensitivityValue: (percent: number) => (percent === 0 ? "Désactivé" : `${percent}%`),
  hearMyself: "M'entendre",
  hearMyselfHint:
    "Entends ton micro comme les autres l'entendront. Utilise un casque pour éviter l'écho.",
  hearMyselfInCall: "Indisponible pendant un appel.",

  // The soundboard (design 2026-11-18 soundboard.md section 6): the call bar's panel, the
  // playing chip, the voice settings' group, Space settings > Sounds and the upload dialog.
  soundboard: {
    open: "Table de sons",
    notAllowed: "Ton rôle ne peut pas utiliser la table de sons ici.",
    packs: "Packs de sons",
    tabSpace: "Ce Space",
    tabGroup: "Ce groupe",
    tabDefault: "Par défaut",
    tabFavourites: "Favoris",
    thisSpace: "ce Space",
    thisGroup: "ce groupe",
    sharedIn: (place: string) => `Partagés avec tout le monde dans ${place}`,
    defaultHint: "Sons intégrés, les mêmes pour tous",
    favouritesHint: "Tes sons en favori. Cette liste n'est visible que par toi.",
    addingTo: (place: string) => `Ajout dans ${place}. Tout le monde là-bas pourra le jouer.`,
    addTo: (place: string) => `Ajouter un son dans ${place}`,
    tabPersonal: "Mes sons",
    personalHint: "Tes propres sons. Ils se jouent dans chaque Space et chaque appel.",
    personalOff: "Ce Space a désactivé les sons personnels.",
    addingToPersonal: "Ajout dans Mes sons. Tu pourras le jouer dans chaque Space et chaque appel.",
    addToPersonal: "Ajouter un son dans Mes sons",
    emptyPersonal: "Pas encore de sons à toi",
    emptyPersonalHint: "Ajoutes-en un et joue-le dans chaque Space et chaque appel.",
    personalUnreachable: "Impossible de joindre l'appareil qui a ce son",
    personalRemoveDetail: "Il quitte Mes sons sur tous tes appareils.",
    personalSwitch: "Les membres peuvent jouer leurs propres sons",
    personalSwitchHint: "Les sons de Mes sons de chaque membre se jouent dans les salons vocaux de ce Space. Désactive-le pour n'autoriser que les sons de ce Space et le pack par défaut.",
    search: "Rechercher des sons",
    clearSearch: "Effacer la recherche",
    noMatches: "Aucun son ne correspond.",
    mute: "Couper la table de sons",
    unmute: "Rétablir la table de sons",
    volume: "Volume de la table de sons",
    volumeValue: (percent: number) => `${percent}%`,
    manage: "Gérer les sons",
    more: "Plus d'options de la table de sons",
    credits: "Crédits des sons",
    backToSounds: "Retour aux sons",
    creditOriginal: "Œuvre originale, CC0",
    grid: "Sons",
    play: (name: string) => `Jouer ${name}`,
    preview: (name: string) => `Écouter ${name}`,
    stopPreview: (name: string) => `Arrêter l'écoute de ${name}`,
    favourite: (name: string) => `Ajouter ${name} aux favoris`,
    unfavourite: (name: string) => `Retirer ${name} des favoris`,
    seconds: (value: string) => `${value} s`,
    comingSoon: "Bientôt disponible",
    notDownloaded: "Pas encore sur cet appareil. Appuie pour télécharger.",
    downloading: "Téléchargement",
    notEveryone: "Pas accessible à tout le monde dans cet appel",
    playing: "En lecture",
    wait: (seconds: number) => `Attends ${seconds} s`,
    otherSpaceSound: "Son d'un autre Space",
    unknownSound: "un son",
    someone: "Quelqu'un",
    emptySpace: "Ce Space n'a pas encore de sons",
    emptyGroup: "Ce groupe n'a pas encore de sons",
    emptyFavourites: "Aucun favori pour l'instant",
    emptyFavouritesHint: "Mets un son en favori pour le garder ici.",
    loadFailed: "Impossible de charger le pack",
    retry: "Réessayer",
    played: (name: string, sound: string) => `${name} a joué ${sound}`,
    youPlayed: (sound: string) => `Tu as joué ${sound}`,
    mutedChip: "Coupé",
    unmuteAction: "Rétablir",
    mutedToast: "Table de sons coupée",
    unmutedToast: "Table de sons rétablie",
    peopleSounds: "Sons par personne",
    peerVolume: "Volume de la table de sons",
    peerMute: "Couper ses sons",
    peerUnmute: "Rétablir ses sons",
    peerVolumeOf: (name: string) => `Volume des sons de ${name}`,
    peerMuteOf: (name: string) => `Couper les sons de ${name}`,
    peerUnmuteOf: (name: string) => `Rétablir les sons de ${name}`,
    count: (count: number, max: number) => `${count} sur ${max} sons`,
    add: "Ajouter un son",
    packFull: "Le pack de sons de ce Space est plein (48). Retires-en un pour en ajouter un autre.",
    edit: (name: string) => `Modifier ${name}`,
    remove: (name: string) => `Retirer ${name}`,
    removeTitle: (name: string) => `Retirer ${name} ?`,
    removeDetail: "Il quitte le pack de sons pour tout le monde et libère sa place.",
    removeConfirm: "Retirer le son",
    removed: "Son retiré",
    addedBy: (name: string) => `Ajouté par ${name}`,
    kilobytes: (value: string) => `${value} Ko`,
    addTitle: "Ajouter un son",
    editTitle: "Modifier le son",
    chooseFile: "Choisir un fichier audio",
    chooseOther: "Choisir un autre fichier",
    trim: "Partie à garder",
    trimStart: "Début",
    trimEnd: "Fin",
    selection: (seconds: string) => `Sélection : ${seconds} s`,
    name: "Nom",
    namePlaceholder: "Nomme ton son",
    nameInvalid: "Utilise 1 à 32 caractères.",
    emoji: "Émoji",
    emojiInvalid: "Utilise un seul émoji.",
    previewUpload: "Écouter",
    stopUpload: "Arrêter",
    save: "Enregistrer",
    reading: "Lecture du fichier",
    decoding: "Vérification du son",
    saving: "Préparation de ton son",
    added: "Son ajouté",
    saved: "Son enregistré",
    errorMessage: (code: string): string => commandErrorMessage("fr", code),
    default: {
      airhorn: "Corne",
      rimshot: "Rimshot",
      sadTrombone: "Trombone triste",
      crickets: "Grillons",
      recordScratch: "Rayure de disque",
      applause: "Applaudissements",
      bonk: "Bonk",
      bassDrop: "Bass drop",
      wow: "Waouh",
      laughTrack: "Rires en boîte",
      ding: "Ding",
      failBuzzer: "Buzzer d'échec",
      drumroll: "Roulement de tambour",
      crowdCheer: "Acclamations",
    },
  },
} as const;
