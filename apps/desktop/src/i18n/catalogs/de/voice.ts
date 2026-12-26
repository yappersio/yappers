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
  joinWithCamera: "Mit Kamera beitreten",
  joinVideo: "Videoanruf beitreten",
  previousCameras: "Zurück",
  nextCameras: "Weiter",
  cameraPage: (page: number, pages: number) => `${page} / ${pages}`,
  cameraFocus: (name: string) => `Kamera von ${name} vergrößern`,
  cameraUnfocus: (name: string) => `Kamera von ${name} verkleinern`,
  callPeople: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Person in diesem Anruf" : `${count} Personen in diesem Anruf`;
  },

  // Channel list.
  joinChannel: (name: string) => `Sprachkanal ${name} beitreten`,
  connectedChannel: (name: string) => `Sprachkanal ${name}, verbunden`,
  joiningChannel: (name: string) => `Sprachkanal ${name} wird betreten\u2026`,
  participantsLabel: (name: string) => `In ${name}`,
  channelActions: (name: string) => `Aktionen für ${name}`,
  countIn: "in",
  joinHint: "Beitreten",
  you: "Du",
  youSuffix: "(du)",
  youTag: "Du",
  speaking: "Spricht",
  muted: "Stumm",
  /** A card's state chip, where the room is one compact line. */
  mutedShort: "Mikrofon stumm",
  deafened: "Ton aus",
  cameraOn: "Kamera an",
  listening: "Hört zu",
  linkConnecting: "Verbinden\u2026",
  connectionLostReconnecting: "Verbindung verloren, wird wiederhergestellt…",
  linkReconnecting: "Verbindung wird wiederhergestellt\u2026",
  // A participant the local account blocked (plan slice S40): still in the channel, never played.
  blocked: "Blockiert",
  blockedHint: "Du hast die Person blockiert, daher hörst du sie nicht.",

  // Voice stage.
  stageMeta: (count: number) => `Sprachchat \u00b7 ${count} verbunden`,
  // Before this device joins, the count is who is there, never a connection of its own.
  stageMetaHere: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "Sprachchat \u00b7 1 Person hier" : `Sprachchat \u00b7 ${count} Personen hier`;
  },
  // The call stage's tiles and cards (M6).
  screenOf: (name: string) => `Bildschirm von ${name}`,
  watch: "Zuschauen",
  switchStream: "Wechseln",
  ownScreen: "Du teilst deinen Bildschirm",
  screenPaused: "Video pausiert, damit der Anruf flüssig bleibt",
  cannotPlay: "Dieses Gerät kann dieses Video nicht abspielen",
  streamerFull: "Die Verbindung der streamenden Person schafft gerade keine weiteren Zuschauer. Neuer Versuch läuft…",
  shownInCallPanel: "Im Anrufpanel angezeigt",
  statsTitle: "Stream-Statistik",
  statsReceived: (fps: number) => `Empfangen: ${fps} fps`,
  statsDecoded: (fps: number) => `Dekodiert: ${fps} fps`,
  statsDelay: (ms: number) => `Verzögerung: etwa ${ms} ms`,
  statsDelayUnknown: "Verzögerung: nicht gemessen",
  statsFrozen: (count: number, seconds: number) =>
    count === 0 ? "Eingefroren: nie" : `Eingefroren: ${count}-mal, ${seconds} s`,
  statsPathUnknown: "Pfad: nicht gemessen",
  live: "Live",
  liveFor: (minutes: number) => {
    if (minutes === 0) return "Seit weniger als einer Minute live";
    const plural = new Intl.PluralRules("de-DE").select(minutes);
    return plural === "one" ? "Seit 1 Minute live" : `Seit ${minutes} Minuten live`;
  },
  inCallFor: (minutes: number) => {
    if (minutes === 0) return "Seit weniger als einer Minute im Anruf";
    const plural = new Intl.PluralRules("de-DE").select(minutes);
    return plural === "one" ? "Seit 1 Minute im Anruf" : `Seit ${minutes} Minuten im Anruf`;
  },
  stageMetaLoading: "Sprachchat",
  kickerVoice: "Sprachchat",
  participantsError: "Wer in diesem Kanal ist, konnte nicht geladen werden.",
  rttShort: (ms: number) => `${ms} ms`,
  pathSelf: "Dieses Gerät",
  pathDirect: "Direkt",
  pathDirectRtt: (ms: number) => `Direkt \u00b7 ${ms} ms`,
  pathRelayed: "Über Relay",
  pathRelayedRtt: (ms: number) => `Über Relay \u00b7 ${ms} ms`,
  pathRelayShort: "Relay",
  viaRelay: "Über Relay",
  emptyTitle: "Noch ist niemand hier.",
  emptyDescription: "Tritt bei, um zu starten.",
  joinVoice: "Sprachkanal beitreten",
  callControls: "Anrufsteuerung",
  leaveShort: "Verlassen",

  // Voice session (context column).
  sessionTitle: "Sprachsitzung",
  sessionPeople: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Person" : `${count} Personen`;
  },
  linksTitle: "Verbindungen",
  connectedOf: (linked: number, total: number) => `${linked}/${total}`,
  connectedWord: "verbunden",
  perPeerHeading: "Pro Person",
  yourAudioHeading: "Dein Audio",
  latencyKey: "Latenz",
  nodeLabel: (code: string) => `Node ${code}`,
  connectionHeading: "Verbindung",
  audioHeading: "Audio",
  joinedAt: (time: string) => `Beigetreten ${time}`,


  // Voice panel.
  panelLabel: "Sprachchat",
  connected: "Sprachchat verbunden",
  joining: "Verbinden\u2026",
  connectedNoAudio: "Verbunden ohne Audio",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  placeSeparator: " / ",
  openStage: (place: string) => `${place}. Sprachbühne öffnen`,
  pttShort: "PTT",
  pingLabel: (ms: number) => `Langsamste Roundtrip-Zeit in diesem Anruf: ${ms} ms`,
  pingHint: "Die langsamste Verzögerung zu jemandem in diesem Anruf.",
  mute: "Stummschalten",
  deafen: "Ton aus",
  settings: "Sprachchat-Einstellungen",
  closeSettings: "Sprachchat-Einstellungen schließen",
  pushToTalkHint: (key: string) => `Push-to-Talk: ${key} halten`,
  transmitting: "Überträgt",
  retryMedia: "Erneut versuchen",
  openSettings: "Einstellungen öffnen",
  // Large calls (P-VOICE-FORWARDERS).
  relayingFor: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "Audio wird für 1 Person weitergeleitet" : `Audio wird für ${count} Personen weitergeleitet`;
  },
  tryAnotherRoute: "Andere Route versuchen",
  callNotice: (notice: ScopedVoiceCallNotice): string => {
    switch (notice) {
      case "full":
        return "Dieser Anruf ist voll (75 Personen).";
      case "full_capacity":
        return "Dieser Anruf kann gerade keine weiteren Personen aufnehmen.";
      case "needs_update":
        return "Jemand hier muss Yappers aktualisieren, bevor mehr beitreten können.";
      case "struggling":
        return "Deine Verbindung ist schwach: Du hörst weniger Personen gleichzeitig.";
      case "reconnecting":
        return "Audio wird neu verbunden\u2026";
      case "links_down":
        return "Verbindung wird wiederhergestellt\u2026";
      case "connection_lost":
        return "Anruf beendet: Verbindung verloren";
    }
  },
  mediaError: (code: ScopedVoiceMediaError): string => commandErrorMessage("de", code, "voice.mediaError"),
  actionError: (code: string): string => commandErrorMessage("de", code, "voice.actionError"),

  // Devices and push-to-talk (settings popover and settings section).
  inputDevice: "Eingabegerät",
  outputDevice: "Ausgabegerät",
  cameraDevice: "Kamera",
  systemDefault: "Systemstandard",
  systemDefaultIs: (name: string) => `Systemstandard · ${name}`,
  systemDefaultNoMicrophone: "Systemstandard · kein Mikrofon",
  noMicrophone: "Kein Mikrofon",
  defaultDevice: (name: string) => `${name} (Standard)`,
  unnamedDevice: "Unbenanntes Gerät",
  unavailableDevice: "Nicht verfügbares Gerät",
  unavailableDeviceHint: "Dieses Gerät ist nicht verbunden. Wähle ein anderes.",
  devicesLoading: "Audiogeräte werden geladen\u2026",
  devicesUnavailable: "Liste der Audiogeräte nicht verfügbar",
  inputMode: "Eingabemodus",
  voiceActivity: "Sprachaktivität",
  pushToTalk: "Push-to-Talk",
  pushToTalkKey: "Push-to-Talk-Taste",
  pushToTalkKeyHint: "Drücke die Schaltfläche und dann die Taste, die du zum Sprechen halten willst.",
  pushToTalkOff: "Wähle Push-to-Talk, um eine Taste zu verwenden.",
  recordKey: "Taste wählen",
  recordingKey: "Drücke eine Taste\u2026 (Esc bricht ab)",
  clearKey: "Entfernen",
  globalShortcut: "Funktioniert auch in anderen Apps",
  globalShortcutHint: "Andere Apps erhalten diese Taste nicht, solange sie verwendet wird.",
  globalShortcutActive: "Funktioniert in jeder App, solange du in einem Sprachkanal bist.",
  globalShortcutFailed: (key: string) =>
    `${key} konnte nicht für alle Apps festgelegt werden; es funktioniert nur in Yappers. Wähle eine andere Taste.`,
  modifierCtrl: "Strg",
  modifierAlt: "Alt",
  modifierShift: "Umschalt",
  modifierMeta: "Win",
  keyName: (code: string, fallback: string): string => {
    switch (code) {
      case "Space":
        return "Leertaste";
      case "Enter":
      case "NumpadEnter":
        return "Eingabe";
      case "Tab":
        return "Tab";
      case "Backspace":
        return "Rücktaste";
      case "CapsLock":
        return "Feststelltaste";
      case "Insert":
        return "Einfg";
      case "Delete":
        return "Entf";
      case "Home":
        return "Pos1";
      case "End":
        return "Ende";
      case "PageUp":
        return "Bild auf";
      case "PageDown":
        return "Bild ab";
      case "ArrowUp":
        return "Pfeil oben";
      case "ArrowDown":
        return "Pfeil unten";
      case "ArrowLeft":
        return "Pfeil links";
      case "ArrowRight":
        return "Pfeil rechts";
      default:
        return fallback;
    }
  },

  // Per-person volume (test round 1, T12): the menu of a voice participant. Kept on this device
  // only; the other person is never told.
  participantActions: (name: string) => `Aktionen für ${name}`,
  viewProfile: "Profil anzeigen",
  participantVolume: "Lautstärke",
  participantVolumeValue: (percent: number) => `${percent}%`,
  muteForMe: "Für mich stummschalten",
  unmuteForMe: "Für mich Ton an",
  mutedForMe: "Für dich stumm",
  volumeNotKept: "Diese Lautstärke gilt jetzt, konnte aber nicht auf diesem Gerät gespeichert werden.",
  volumeRefused: "Die Lautstärke konnte nicht geändert werden.",

  // AI noise suppression and the microphone test (test round 1, T17 and T27), in the voice settings.
  aiNoiseSuppression: "KI-Rauschunterdrückung",
  aiNoiseSuppressionHint:
    "Entfernt Tastatur-, Lüfter- und andere Geräusche auf diesem Gerät.",
  systemEcho: "Ton anderer Apps entfernen",
  systemEchoHint:
    "Hält Musik und Videos auf diesem Computer aus deinem Mikrofon heraus. Ein Mac fragt einmal um Erlaubnis.",
  micTestTitle: "Mikrofontest",
  micTestDescription:
    "Sprich, um dein Mikrofon zu prüfen. Hier wird nichts gesendet.",
  micLevel: "Eingangspegel",
  micTestStarting: "Mikrofon wird gestartet…",
  micTestListening: "Dein Mikrofon wird getestet.",
  micTestInCall: "Du bist in einem Anruf; der Pegel zeigt dein Anrufmikrofon.",
  micTestMuted: "Du bist im Anruf stummgeschaltet; es wird nichts gesendet.",
  micTestFailed: "Der Mikrofontest konnte deine Geräte nicht verwenden.",
  inputSensitivity: "Eingangsempfindlichkeit",
  inputSensitivityHint:
    "Geräusche unter der Linie werden nicht gesendet. Aus sendet alles.",
  sensitivityValue: (percent: number) => (percent === 0 ? "Aus" : `${percent}%`),
  hearMyself: "Mich selbst hören",
  hearMyselfHint:
    "Höre dein Mikrofon so, wie andere es hören. Verwende Kopfhörer, um Echos zu vermeiden.",
  hearMyselfInCall: "Während eines Anrufs nicht verfügbar.",

  // The soundboard (design 2026-11-18 soundboard.md section 6): the call bar's panel, the
  // playing chip, the voice settings' group, Space settings > Sounds and the upload dialog.
  soundboard: {
    open: "Soundboard",
    notAllowed: "Deine Rolle kann das Soundboard hier nicht verwenden.",
    packs: "Sound-Pakete",
    tabSpace: "Dieser Space",
    tabGroup: "Diese Gruppe",
    tabDefault: "Standard",
    tabFavourites: "Favoriten",
    thisSpace: "diesem Space",
    thisGroup: "dieser Gruppe",
    sharedIn: (place: string) => `Geteilt mit allen in ${place}`,
    defaultHint: "Mitgelieferte Sounds, für alle gleich",
    favouritesHint: "Deine markierten Sounds. Nur du siehst diese Liste.",
    addingTo: (place: string) => `Wird zu ${place} hinzugefügt. Alle dort können ihn abspielen.`,
    addTo: (place: string) => `Sound zu ${place} hinzufügen`,
    tabPersonal: "Meine Sounds",
    personalHint: "Deine eigenen Sounds. Sie spielen in jedem Space und jedem Anruf.",
    personalOff: "Dieser Space hat persönliche Sounds ausgeschaltet.",
    addingToPersonal: "Wird zu Meine Sounds hinzugefügt. Du kannst ihn in jedem Space und jedem Anruf abspielen.",
    addToPersonal: "Sound zu Meine Sounds hinzufügen",
    emptyPersonal: "Noch keine eigenen Sounds",
    emptyPersonalHint: "Füge einen hinzu und spiele ihn in jedem Space und jedem Anruf.",
    personalUnreachable: "Das Gerät mit diesem Sound war nicht erreichbar",
    personalRemoveDetail: "Er verschwindet auf allen deinen Geräten aus Meine Sounds.",
    personalSwitch: "Mitglieder können ihre eigenen Sounds abspielen",
    personalSwitchHint: "Sounds aus „Meine Sounds“ der Mitglieder spielen in den Sprachkanälen dieses Space. Schalte es aus, um nur die Sounds dieses Space und das Standard-Paket zu erlauben.",
    search: "Sounds suchen",
    clearSearch: "Suche leeren",
    noMatches: "Keine Sounds passen.",
    mute: "Soundboard stummschalten",
    unmute: "Soundboard-Ton an",
    volume: "Soundboard-Lautstärke",
    volumeValue: (percent: number) => `${percent}%`,
    manage: "Sounds verwalten",
    more: "Weitere Soundboard-Optionen",
    credits: "Sound-Quellen",
    backToSounds: "Zurück zu den Sounds",
    creditOriginal: "Eigenes Werk, CC0",
    grid: "Sounds",
    play: (name: string) => `Spiele ${name}`,
    preview: (name: string) => `Vorschau von ${name}`,
    stopPreview: (name: string) => `Vorschau von ${name} stoppen`,
    favourite: (name: string) => `Füge ${name} zu Favoriten hinzu`,
    unfavourite: (name: string) => `Entferne ${name} aus Favoriten`,
    seconds: (value: string) => `${value} s`,
    comingSoon: "Demnächst",
    notDownloaded: "Noch nicht auf diesem Gerät. Tippen zum Herunterladen.",
    downloading: "Wird heruntergeladen",
    notEveryone: "Nicht für alle in diesem Anruf verfügbar",
    playing: "Wird abgespielt",
    wait: (seconds: number) => `Warte ${seconds} s`,
    otherSpaceSound: "Sound aus einem anderen Space",
    unknownSound: "ein Sound",
    someone: "Jemand",
    emptySpace: "Dieser Space hat noch keine Sounds",
    emptyGroup: "Diese Gruppe hat noch keine Sounds",
    emptyFavourites: "Noch keine Favoriten",
    emptyFavouritesHint: "Markiere einen Sound mit einem Stern, um ihn hier zu behalten.",
    loadFailed: "Das Paket konnte nicht geladen werden",
    retry: "Erneut versuchen",
    played: (name: string, sound: string) => `${name} hat ${sound} abgespielt`,
    youPlayed: (sound: string) => `Du hast ${sound} abgespielt`,
    mutedChip: "Stumm",
    unmuteAction: "Ton an",
    mutedToast: "Soundboard stummgeschaltet",
    unmutedToast: "Soundboard-Ton an",
    peopleSounds: "Sounds nach Person",
    peerVolume: "Soundboard-Lautstärke",
    peerMute: "Sounds der Person stummschalten",
    peerUnmute: "Sounds der Person wieder an",
    peerVolumeOf: (name: string) => `Sound-Lautstärke für ${name}`,
    peerMuteOf: (name: string) => `Sounds von ${name} stummschalten`,
    peerUnmuteOf: (name: string) => `Sounds von ${name} wieder an`,
    count: (count: number, max: number) => `${count} von ${max} Sounds`,
    add: "Sound hinzufügen",
    packFull: "Das Sound-Paket dieses Space ist voll (48). Entferne einen, um einen weiteren hinzuzufügen.",
    edit: (name: string) => `Bearbeite ${name}`,
    remove: (name: string) => `Entferne ${name}`,
    removeTitle: (name: string) => `${name} entfernen?`,
    removeDetail: "Er verlässt das Sound-Paket für alle und gibt seinen Platz frei.",
    removeConfirm: "Sound entfernen",
    removed: "Sound entfernt",
    addedBy: (name: string) => `Hinzugefügt von ${name}`,
    kilobytes: (value: string) => `${value} KB`,
    addTitle: "Sound hinzufügen",
    editTitle: "Sound bearbeiten",
    chooseFile: "Sound-Datei auswählen",
    chooseOther: "Andere Datei auswählen",
    trim: "Teil zum Behalten",
    trimStart: "Start",
    trimEnd: "Ende",
    selection: (seconds: string) => `${seconds} s ausgewählt`,
    name: "Name",
    namePlaceholder: "Benenne deinen Sound",
    nameInvalid: "Verwende 1 bis 32 Zeichen.",
    emoji: "Emoji",
    emojiInvalid: "Verwende ein einzelnes Emoji.",
    previewUpload: "Vorschau",
    stopUpload: "Stopp",
    save: "Speichern",
    reading: "Datei wird gelesen",
    decoding: "Sound wird geprüft",
    saving: "Dein Sound wird vorbereitet",
    added: "Sound hinzugefügt",
    saved: "Sound gespeichert",
    errorMessage: (code: string): string => commandErrorMessage("de", code),
    default: {
      airhorn: "Tröte",
      rimshot: "Rimshot",
      sadTrombone: "Traurige Posaune",
      crickets: "Grillen",
      recordScratch: "Kratzer",
      applause: "Applaus",
      bonk: "Bonk",
      bassDrop: "Bass-Drop",
      wow: "Wow",
      laughTrack: "Lachkonserve",
      ding: "Ding",
      failBuzzer: "Fehler-Summer",
      drumroll: "Trommelwirbel",
      crowdCheer: "Jubel",
    },
  },
} as const;
