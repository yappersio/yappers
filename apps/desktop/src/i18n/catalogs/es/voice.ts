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
  joinWithCamera: "Unirse con cámara",
  joinVideo: "Unirse a videollamada",
  previousCameras: "Anterior",
  nextCameras: "Siguiente",
  cameraPage: (page: number, pages: number) => `${page} / ${pages}`,
  cameraFocus: (name: string) => `Ampliar la cámara de ${name}`,
  cameraUnfocus: (name: string) => `Reducir la cámara de ${name}`,
  callPeople: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? "1 persona en esta llamada"
      : `${count} personas en esta llamada`;
  },

  // Channel list.
  joinChannel: (name: string) => `Unirse al canal de voz ${name}`,
  connectedChannel: (name: string) => `Canal de voz ${name}, conectado`,
  joiningChannel: (name: string) => `Uniéndose al canal de voz ${name}\u2026`,
  participantsLabel: (name: string) => `En ${name}`,
  channelActions: (name: string) => `Acciones para ${name}`,
  countIn: "en",
  joinHint: "Unirse",
  you: "Tú",
  youSuffix: "(tú)",
  youTag: "Tú",
  speaking: "Hablando",
  muted: "Silenciado",
  /** A card's state chip, where the room is one compact line. */
  mutedShort: "Micrófono silenciado",
  deafened: "Ensordecido",
  cameraOn: "Cámara activada",
  listening: "Escuchando",
  linkConnecting: "Conectando\u2026",
  connectionLostReconnecting: "Conexión perdida, reconectando…",
  linkReconnecting: "Reconectando\u2026",
  // A participant the local account blocked (plan slice S40): still in the channel, never played.
  blocked: "Bloqueado",
  blockedHint: "Lo bloqueaste, así que no lo oyes.",

  // Voice stage.
  stageMeta: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? `Voz \u00b7 ${count} conectado` : `Voz \u00b7 ${count} conectados`;
  },
  // Before this device joins, the count is who is there, never a connection of its own.
  stageMetaHere: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? "Voz \u00b7 1 persona aquí"
      : `Voz \u00b7 ${count} personas aquí`;
  },
  // The call stage's tiles and cards (M6).
  screenOf: (name: string) => `Pantalla de ${name}`,
  watch: "Mirar",
  switchStream: "Cambiar",
  ownScreen: "Estás compartiendo tu pantalla",
  screenPaused: "Vídeo en pausa para mantener la llamada fluida",
  cannotPlay: "Este dispositivo no puede reproducir este vídeo",
  streamerFull: "La conexión de quien transmite no admite más espectadores ahora mismo. Volviendo a intentarlo…",
  shownInCallPanel: "Se muestra en el panel de llamada",
  statsTitle: "Estadísticas de la transmisión",
  statsReceived: (fps: number) => `Recibidos: ${fps} fps`,
  statsDecoded: (fps: number) => `Decodificados: ${fps} fps`,
  statsDelay: (ms: number) => `Retraso: unos ${ms} ms`,
  statsDelayUnknown: "Retraso: no medido",
  statsFrozen: (count: number, seconds: number) => {
    if (count === 0) return "Congelado: nunca";
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? `Congelado: 1 vez, ${seconds} s`
      : `Congelado: ${count} veces, ${seconds} s`;
  },
  statsPathUnknown: "Ruta: no medida",
  live: "En directo",
  liveFor: (minutes: number) => {
    const rules = new Intl.PluralRules("es-ES");
    if (minutes === 0) return "En directo desde hace menos de un minuto";
    return rules.select(minutes) === "one"
      ? "En directo desde hace 1 minuto"
      : `En directo desde hace ${minutes} minutos`;
  },
  inCallFor: (minutes: number) => {
    const rules = new Intl.PluralRules("es-ES");
    if (minutes === 0) return "En la llamada desde hace menos de un minuto";
    return rules.select(minutes) === "one"
      ? "En la llamada desde hace 1 minuto"
      : `En la llamada desde hace ${minutes} minutos`;
  },
  stageMetaLoading: "Voz",
  kickerVoice: "Voz",
  participantsError: "No se pudo cargar quién está en este canal.",
  rttShort: (ms: number) => `${ms} ms`,
  pathSelf: "Este dispositivo",
  pathDirect: "Directa",
  pathDirectRtt: (ms: number) => `Directa \u00b7 ${ms} ms`,
  pathRelayed: "Por retransmisión",
  pathRelayedRtt: (ms: number) => `Por retransmisión \u00b7 ${ms} ms`,
  pathRelayShort: "Retransmisión",
  viaRelay: "Por retransmisión",
  emptyTitle: "Aún no hay nadie aquí.",
  emptyDescription: "Únete para empezar.",
  joinVoice: "Unirse a voz",
  callControls: "Controles de llamada",
  leaveShort: "Salir",

  // Voice session (context column).
  sessionTitle: "Sesión de voz",
  sessionPeople: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one" ? "1 persona" : `${count} personas`;
  },
  linksTitle: "Enlaces",
  connectedOf: (linked: number, total: number) => `${linked}/${total}`,
  connectedWord: "conectados",
  perPeerHeading: "Por conexión",
  yourAudioHeading: "Tu audio",
  latencyKey: "Latencia",
  nodeLabel: (code: string) => `Nodo ${code}`,
  connectionHeading: "Conexión",
  audioHeading: "Audio",
  joinedAt: (time: string) => `Te uniste ${time}`,


  // Voice panel.
  panelLabel: "Voz",
  connected: "Voz conectada",
  joining: "Conectando\u2026",
  connectedNoAudio: "Conectado sin audio",
  channelInSpace: (channel: string, space: string) => `${channel} / ${space}`,
  placeSeparator: " / ",
  openStage: (place: string) => `${place}. Abrir el escenario de voz`,
  pttShort: "PTT",
  pingLabel: (ms: number) => `Ida y vuelta más lenta en esta llamada: ${ms} ms`,
  pingHint: "El retraso más lento hasta cualquier persona de esta llamada.",
  mute: "Silenciar",
  deafen: "Ensordecer",
  settings: "Ajustes de voz",
  closeSettings: "Cerrar los ajustes de voz",
  pushToTalkHint: (key: string) => `Pulsar para hablar: mantén ${key}`,
  transmitting: "Transmitiendo",
  retryMedia: "Reintentar",
  openSettings: "Abrir Ajustes",
  // Large calls (P-VOICE-FORWARDERS).
  relayingFor: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? "Retransmitiendo audio para 1 persona"
      : `Retransmitiendo audio para ${count} personas`;
  },
  tryAnotherRoute: "Probar otra ruta",
  callNotice: (notice: ScopedVoiceCallNotice): string => {
    switch (notice) {
      case "full":
        return "Esta llamada está llena (75 personas).";
      case "full_capacity":
        return "Esta llamada no admite más personas ahora mismo.";
      case "needs_update":
        return "Alguien de aquí debe actualizar Yappers antes de que puedan entrar más.";
      case "struggling":
        return "Tu conexión va mal: oyes a menos personas a la vez.";
      case "reconnecting":
        return "Reconectando el audio\u2026";
      case "links_down":
        return "Reconectando\u2026";
      case "connection_lost":
        return "Llamada terminada: se perdió la conexión";
    }
  },
  mediaError: (code: ScopedVoiceMediaError): string => commandErrorMessage("en", code, "voice.mediaError"),
  actionError: (code: string): string => commandErrorMessage("en", code, "voice.actionError"),

  // Devices and push-to-talk (settings popover and settings section).
  inputDevice: "Dispositivo de entrada",
  outputDevice: "Dispositivo de salida",
  cameraDevice: "Cámara",
  systemDefault: "Predeterminado del sistema",
  systemDefaultIs: (name: string) => `Predeterminado del sistema · ${name}`,
  systemDefaultNoMicrophone: "Predeterminado del sistema · sin micrófono",
  noMicrophone: "Sin micrófono",
  defaultDevice: (name: string) => `${name} (predeterminado)`,
  unnamedDevice: "Dispositivo sin nombre",
  unavailableDevice: "Dispositivo no disponible",
  unavailableDeviceHint: "Este dispositivo no está conectado. Elige otro.",
  devicesLoading: "Cargando dispositivos de audio\u2026",
  devicesUnavailable: "Lista de dispositivos de audio no disponible",
  inputMode: "Modo de entrada",
  voiceActivity: "Actividad de voz",
  pushToTalk: "Pulsar para hablar",
  pushToTalkKey: "Tecla de pulsar para hablar",
  pushToTalkKeyHint: "Pulsa el botón y luego la tecla que debes mantener mientras hablas.",
  pushToTalkOff: "Elige Pulsar para hablar para usar una tecla.",
  recordKey: "Elegir una tecla",
  recordingKey: "Pulsa una tecla\u2026 (Esc cancela)",
  clearKey: "Borrar",
  globalShortcut: "Funciona también en otras apps",
  globalShortcutHint: "Las demás apps no reciben esta tecla mientras está en uso.",
  globalShortcutActive: "Funciona en todas las apps mientras estás en un canal de voz.",
  globalShortcutFailed: (key: string) =>
    `${key} no se pudo configurar para todas las apps; solo funciona en Yappers. Elige otra tecla.`,
  modifierCtrl: "Ctrl",
  modifierAlt: "Alt",
  modifierShift: "Mayús",
  modifierMeta: "Win",
  keyName: (code: string, fallback: string): string => {
    switch (code) {
      case "Space":
        return "Espacio";
      case "Enter":
      case "NumpadEnter":
        return "Intro";
      case "Tab":
        return "Tab";
      case "Backspace":
        return "Retroceso";
      case "CapsLock":
        return "Bloq Mayús";
      case "Insert":
        return "Insertar";
      case "Delete":
        return "Suprimir";
      case "Home":
        return "Inicio";
      case "End":
        return "Fin";
      case "PageUp":
        return "Re Pág";
      case "PageDown":
        return "Av Pág";
      case "ArrowUp":
        return "Flecha arriba";
      case "ArrowDown":
        return "Flecha abajo";
      case "ArrowLeft":
        return "Flecha izquierda";
      case "ArrowRight":
        return "Flecha derecha";
      default:
        return fallback;
    }
  },

  // Per-person volume (test round 1, T12): the menu of a voice participant. Kept on this device
  // only; the other person is never told.
  participantActions: (name: string) => `Acciones para ${name}`,
  viewProfile: "Ver perfil",
  participantVolume: "Volumen",
  participantVolumeValue: (percent: number) => `${percent}%`,
  muteForMe: "Silenciar para mí",
  unmuteForMe: "Reactivar para mí",
  mutedForMe: "Silenciado para ti",
  volumeNotKept: "Este volumen se aplica ahora, pero no se pudo guardar en este dispositivo.",
  volumeRefused: "No se pudo cambiar el volumen.",

  // AI noise suppression and the microphone test (test round 1, T17 and T27), in the voice settings.
  aiNoiseSuppression: "Supresión de ruido con IA",
  aiNoiseSuppressionHint:
    "Quita teclado, ventilador y otros ruidos, en este dispositivo.",
  systemEcho: "Quitar el sonido de otras apps",
  systemEchoHint:
    "La música y los vídeos de este ordenador no salen por tu micrófono. Un Mac pide permiso una vez.",
  micTestTitle: "Prueba del micrófono",
  micTestDescription:
    "Habla para comprobar tu micrófono. No se envía nada.",
  micLevel: "Nivel de entrada",
  micTestStarting: "Iniciando el micrófono…",
  micTestListening: "Escuchando tu micrófono.",
  micTestInCall: "Estás en una llamada; el medidor muestra el micrófono de la llamada.",
  micTestMuted: "Estás silenciado en la llamada; no se envía nada.",
  micTestFailed: "La prueba del micrófono no pudo usar tus dispositivos.",
  inputSensitivity: "Sensibilidad de entrada",
  inputSensitivityHint:
    "Los sonidos por debajo de la línea no se envían. Desactivado envía todo.",
  sensitivityValue: (percent: number) => (percent === 0 ? "Desactivado" : `${percent}%`),
  hearMyself: "Oírme",
  hearMyselfHint:
    "Oye tu micrófono como lo oirán los demás. Usa auriculares para evitar el eco.",
  hearMyselfInCall: "No disponible durante una llamada.",

  // The soundboard (design 2026-11-18 soundboard.md section 6): the call bar's panel, the
  // playing chip, the voice settings' group, Space settings > Sounds and the upload dialog.
  soundboard: {
    open: "Panel de sonidos",
    notAllowed: "Tu rol no puede usar el panel de sonidos aquí.",
    packs: "Packs de sonidos",
    tabSpace: "Este Space",
    tabGroup: "Este grupo",
    tabDefault: "Predeterminado",
    tabFavourites: "Favoritos",
    thisSpace: "este Space",
    thisGroup: "este grupo",
    sharedIn: (place: string) => `Compartidos con todos en ${place}`,
    defaultHint: "Sonidos incluidos, iguales para todos",
    favouritesHint: "Tus sonidos marcados. Solo tú ves esta lista.",
    addingTo: (place: string) => `Se añadirá a ${place}. Todos allí podrán reproducirlo.`,
    addTo: (place: string) => `Añadir un sonido a ${place}`,
    tabPersonal: "Mis sonidos",
    personalHint: "Tus propios sonidos. Suenan en todos los Spaces y llamadas.",
    personalOff: "Este Space ha desactivado los sonidos personales.",
    addingToPersonal: "Se añadirá a Mis sonidos. Podrás reproducirlo en todos los Spaces y llamadas.",
    addToPersonal: "Añadir un sonido a Mis sonidos",
    emptyPersonal: "Aún no tienes sonidos propios",
    emptyPersonalHint: "Añade uno y reprodúcelo en todos los Spaces y llamadas.",
    personalUnreachable: "No se pudo contactar con el dispositivo que tiene este sonido",
    personalRemoveDetail: "Se quitará de Mis sonidos en todos tus dispositivos.",
    personalSwitch: "Los miembros pueden reproducir sus propios sonidos",
    personalSwitchHint: "Los sonidos de Mis sonidos de cada miembro suenan en los canales de voz de este Space. Desactívalo para permitir solo los sonidos de este Space y el pack predeterminado.",
    search: "Buscar sonidos",
    clearSearch: "Limpiar búsqueda",
    noMatches: "Ningún sonido coincide.",
    mute: "Silenciar el panel de sonidos",
    unmute: "Reactivar el panel de sonidos",
    volume: "Volumen del panel de sonidos",
    volumeValue: (percent: number) => `${percent}%`,
    manage: "Gestionar sonidos",
    more: "Más opciones del panel de sonidos",
    credits: "Créditos de sonidos",
    backToSounds: "Volver a los sonidos",
    creditOriginal: "Obra original, CC0",
    grid: "Sonidos",
    play: (name: string) => `Reproducir ${name}`,
    preview: (name: string) => `Vista previa de ${name}`,
    stopPreview: (name: string) => `Detener la vista previa de ${name}`,
    favourite: (name: string) => `Añadir ${name} a favoritos`,
    unfavourite: (name: string) => `Quitar ${name} de favoritos`,
    seconds: (value: string) => `${value} s`,
    comingSoon: "Próximamente",
    notDownloaded: "Aún no está en este dispositivo. Pulsa para descargarlo.",
    downloading: "Descargando",
    notEveryone: "No disponible para todos en esta llamada",
    playing: "Reproduciendo",
    wait: (seconds: number) => `Espera ${seconds} s`,
    otherSpaceSound: "Sonido de otro Space",
    unknownSound: "un sonido",
    someone: "Alguien",
    emptySpace: "Este Space aún no tiene sonidos",
    emptyGroup: "Este grupo aún no tiene sonidos",
    emptyFavourites: "Aún no hay favoritos",
    emptyFavouritesHint: "Marca un sonido con estrella para guardarlo aquí.",
    loadFailed: "No se pudo cargar el pack",
    retry: "Reintentar",
    played: (name: string, sound: string) => `${name} reprodujo ${sound}`,
    youPlayed: (sound: string) => `Reprodujiste ${sound}`,
    mutedChip: "Silenciado",
    unmuteAction: "Reactivar",
    mutedToast: "Panel de sonidos silenciado",
    unmutedToast: "Panel de sonidos reactivado",
    peopleSounds: "Sonidos por persona",
    peerVolume: "Volumen del panel de sonidos",
    peerMute: "Silenciar sus sonidos",
    peerUnmute: "Reactivar sus sonidos",
    peerVolumeOf: (name: string) => `Volumen de sonidos de ${name}`,
    peerMuteOf: (name: string) => `Silenciar los sonidos de ${name}`,
    peerUnmuteOf: (name: string) => `Reactivar los sonidos de ${name}`,
    count: (count: number, max: number) => `${count} de ${max} sonidos`,
    add: "Añadir sonido",
    packFull: "El pack de sonidos de este Space está lleno (48). Quita uno para añadir otro.",
    edit: (name: string) => `Editar ${name}`,
    remove: (name: string) => `Quitar ${name}`,
    removeTitle: (name: string) => `¿Quitar ${name}?`,
    removeDetail: "Sale del pack de sonidos para todos y libera su sitio.",
    removeConfirm: "Quitar sonido",
    removed: "Sonido quitado",
    addedBy: (name: string) => `Añadido por ${name}`,
    kilobytes: (value: string) => `${value} KB`,
    addTitle: "Añadir sonido",
    editTitle: "Editar sonido",
    chooseFile: "Elegir un archivo de sonido",
    chooseOther: "Elegir otro archivo",
    trim: "Parte que conservar",
    trimStart: "Inicio",
    trimEnd: "Fin",
    selection: (seconds: string) => `${seconds} s seleccionados`,
    name: "Nombre",
    namePlaceholder: "Ponle nombre a tu sonido",
    nameInvalid: "Usa entre 1 y 32 caracteres.",
    emoji: "Emoji",
    emojiInvalid: "Usa un solo emoji.",
    previewUpload: "Vista previa",
    stopUpload: "Detener",
    save: "Guardar",
    reading: "Leyendo el archivo",
    decoding: "Comprobando el sonido",
    saving: "Preparando tu sonido",
    added: "Sonido añadido",
    saved: "Sonido guardado",
    errorMessage: (code: string): string => commandErrorMessage("en", code),
    default: {
      airhorn: "Bocina",
      rimshot: "Redoble cómico",
      sadTrombone: "Trombón triste",
      crickets: "Grillos",
      recordScratch: "Arañazo de disco",
      applause: "Aplausos",
      bonk: "Golpe",
      bassDrop: "Caída de graves",
      wow: "Guau",
      laughTrack: "Risas enlatadas",
      ding: "Din",
      failBuzzer: "Zumbido de fallo",
      drumroll: "Redoble de tambor",
      crowdCheer: "Ovación",
    },
  },
} as const;
