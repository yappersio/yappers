import { commandErrorMessage } from "../../commandErrors";
// Catalog for screen sharing (T13, `docs/design/screen-share.md`): the Share screen button and the
// live panel, the Go Live modal, the LIVE badge and Watch, the stream stage and its notices, every
// reason a watch or a share ended, the refusals of going live and watching, and Settings > Voice's
// "Help relay calls and streams". The questions asked before a move stops a stream keep the calls catalog
// (`calls.askStopStreamAndMove`): they belong to the one-call rules.

import type { ShareEndedReason } from "../../../features/screenShare/shareController";
import type { MediaEndedReason } from "../../../features/screenShare/watchController";
import type { ShareNotice, ViewerNotice } from "../../../bridge/screenShareBridge";

export const screenShareMessages = {
  // The Share screen button and the live section of the voice panel.
  shareScreen: "Compartir pantalla",
  panelLabel: "Compartir pantalla",
  qualitySummary: (resolution: string, frameRate: number) => `${resolution} · ${frameRate} fps`,
  stop: "Detener",
  stopLabel: "Dejar de compartir tu pantalla",
  changeSource: "Cambiar fuente",
  changeSourceLabel: "Elegir otra pantalla o ventana para compartir",
  // The app's own source picker (Windows).
  chooseScreen: "Elegir una pantalla",
  chooseWindow: "Elegir una ventana",
  noScreens: "No se encontró ninguna pantalla para compartir.",
  noWindows: "No hay ninguna ventana para compartir. Abre primero la app que quieres compartir.",
  screenNumber: (number: number) => `Pantalla ${number}`,
  sourceMinimized: "Restaura la ventana para compartirla",
  shareBusy: "Ya estás compartiendo tu pantalla.",
  sourceSize: (width: number, height: number) => `${width}×${height}`,
  shareThis: "Compartir",
  qualityLabel: "Calidad de la transmisión",
  qualityHint: "Los cambios se aplican en vivo; la transmisión sigue.",
  previewLabel: "Vista previa de lo que compartes",
  sharing: "Compartiendo",
  showShareDetails: "Mostrar detalles del uso compartido",
  hideShareDetails: "Ocultar detalles del uso compartido",
  watchingShort: (count: number) => `${count} viendo`,
  watchingCount: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    if (count === 0) return "Aún no hay nadie mirando";
    return rules.select(count) === "one" ? "1 persona está mirando" : `${count} personas están mirando`;
  },
  viewersLabel: "Quién está mirando",
  viewersTitle: "Mirando tu pantalla",
  viewersEmpty: "Aún nadie. Los demás en la llamada pueden pulsar Mirar.",
  viewersClose: "Cerrar la lista de espectadores",
  watchingInCall: "Mirando en la llamada",
  stats: "Estadísticas",
  statsClose: "Cerrar las estadísticas",
  statsEmpty: "Aún no hay datos; llegan cada 10 segundos.",
  statsUnknown: "–",
  statsEncoding: (encoding: number) => (encoding === 0 ? "Principal" : "Baja"),
  statsCapture: (fps: number, delivered: string, asked: string) =>
    `Captura ${fps} fps · ${delivered} (pedido ${asked})`,
  statsEncode: (fps: number, repeated: number, ms: string) =>
    `Codificación ${fps} fps (${repeated} repetidos) · ${ms} ms`,
  statsSent: (fps: number) => `Enviados ${fps} fps`,
  nativeCapture: "Captura de pantalla integrada",
  nativeCaptureHint:
    "Comparte ventanas y juegos con fluidez. Desactívala si compartir tu pantalla falla en este ordenador.",
  nativeCaptureFailed: "No se pudo cambiar el ajuste. Inténtalo de nuevo.",
  statsPathPage: "Captura: en la página de la app",
  statsPathNative: (way: "monitor" | "crop" | "window", encoder: "hardware" | "software") =>
    `Captura: integrada, ${
      way === "monitor" ? "pantalla completa" : way === "crop" ? "ventana recortada de su pantalla" : "ventana"
    } · codificador ${encoder === "hardware" ? "GPU" : "software"}`,
  statsBitrate: (mbit: string, bpp: string) => `Tasa de bits ${mbit} Mbit/s · ${bpp} bpp`,
  statsKeyframes: (count: number) => `Fotogramas clave ${count}`,
  statsDropped: (total: number, encoder: number, pipeline: number, host: number) =>
    `Descartados ${total} (codificador ${encoder}, canalización ${pipeline}, host ${host})`,

  // The Go Live modal.
  goLiveTitle: "Go Live",
  goLiveIn: (place: string) => `Comparte tu pantalla con todos en ${place}.`,
  goLiveWith: (name: string) => `Comparte tu pantalla con ${name}.`,
  goLiveHere: "Comparte tu pantalla con todos en esta llamada.",
  whatToShare: "Qué compartir",
  screen: "Pantalla",
  screenDescription: "Todo en una de tus pantallas",
  window: "Ventana",
  windowDescription: "Solo la ventana de una app",
  screenOrWindow: "Pantalla o ventana",
  screenOrWindowDescription: "Después, tu sistema pregunta cuál",
  windowTipLead: "Compartir una ventana",
  windowTipLabel: "Compartir una ventana",
  windowTip:
    "Una ventana tapada o minimizada puede actualizarse despacio. Mantenla visible o comparte toda la pantalla.",
  videoDevice: "Dispositivo de vídeo",
  videoDeviceDescription: "Lo que envía una cámara u OBS",
  videoDeviceTipLead: "Dispositivo para emitir",
  videoDeviceTipLabel: "Acerca de los dispositivos de vídeo",
  videoDeviceTip: "Una cámara o una cámara virtual, por ejemplo OBS Virtual Camera.",
  deviceLabel: "Dispositivo",
  deviceUnnamed: (place: number) => `Cámara ${place}`,
  noVideoDevice: "No se encontró ningún dispositivo de vídeo",
  resolution: "Resolución",
  resolutionName: (resolution: "p360" | "p720" | "p1080" | "p1440" | "source") => {
    switch (resolution) {
      case "p360":
        return "360p";
      case "p720":
        return "720p";
      case "p1080":
        return "1080p";
      case "p1440":
        return "1440p";
      case "source":
        return "Fuente";
    }
  },
  frameRate: "Frecuencia de fotogramas",
  frameRateName: (frameRate: number) => `${frameRate} fps`,
  bestFor: "Mejor para",
  smoothMotion: "Movimiento fluido",
  sharpText: "Texto nítido",
  directViewers: (count: number) => {
    const rules = new Intl.PluralRules("es-ES");
    return rules.select(count) === "one"
      ? "Tu conexión alimenta directamente a 1 espectador con esta calidad."
      : `Tu conexión alimenta directamente a unos ${count} espectadores con esta calidad.`;
  },
  directViewersMore: "Todos los demás miran a través de otros espectadores.",
  directViewersNone:
    "Tu conexión no puede emitir con esta calidad. Elige una más baja.",
  privacyMode: "Modo privado: menos espectadores",
  privacyModeHint:
    "Solo retransmisiones, así que hasta 1080p a 30 fps.",
  onlyThisCall: "Solo pueden mirar las personas de esta llamada.",
  pickerNextDevice: "La transmisión empieza con el dispositivo que elegiste.",
  pickerNextSystem: "Después, tu sistema pregunta qué pantalla o ventana compartir.",
  pickerNextScreen: "Después, tu sistema pregunta qué pantalla compartir.",
  pickerNextWindow: "Después, tu sistema pregunta qué ventana compartir.",
  includeSound: "Incluir sonido",
  includeSoundHint: "Todo el audio del ordenador excepto Yappers",
  goLive: "Go Live",
  goLiveWorking: "Esperando tu elección…",
  noQualityOffered: "Este dispositivo no puede codificar vídeo para compartir.",
  loadingSettings: "Comprobando qué puede compartir este dispositivo…",

  // Going live, changing the source or the quality: what went wrong.
  startFailure: (reason: "unsupported" | "capture_failed" | "backend", code: string): string => {
    if (reason === "unsupported") {
      return "Este dispositivo no puede compartir con esta calidad. Elige una más baja.";
    }
    if (reason === "capture_failed") {
      return "No se pudo capturar tu pantalla. Permite la grabación de pantalla para Yappers en los ajustes del sistema.";
    }
    return commandErrorMessage("en", code, "screenShare.startFailure");
  },
  changeSourceFailed: "No se pudo compartir la nueva fuente. Tu transmisión continúa con la anterior.",
  // macOS refused the capture (SS8).
  captureDenied: "Permite Yappers en Ajustes del Sistema > Privacidad > Grabación de pantalla.",
  deviceDenied: "Permite el acceso a la cámara para Yappers en los ajustes de tu sistema.",
  deviceFailed: "No se pudo abrir este dispositivo de vídeo. Cierra otras apps que lo usen o elige otro.",
  openSettings: "Abrir Ajustes",
  soundBlocked: "Los espectadores no reciben sonido. Permite la grabación de audio del sistema en Ajustes del Sistema.",
  qualityFailed: "Esa calidad no está disponible mientras emites en directo.",
  soundFailed: "No se pudo cambiar el sonido. Tu transmisión continúa como estaba.",

  // The sharer is told why a stream stopped (a stop by the person, or leaving the call, is not news).
  shareEnded: (reason: Exclude<ShareEndedReason, "stopped" | "call_left">): string => commandErrorMessage("en", "screen_share_ended_" + reason, "screenShare.shareEnded"),
  shareNotice: (notice: ShareNotice): string => {
    switch (notice) {
      case "capture_limited":
        return "Este dispositivo tiene problemas para capturar o codificar el vídeo.";
      case "viewer_skips":
        return "Un espectador informó de saltos de fotogramas. Se redujo la calidad.";
      case "path_pressure":
        return "La ruta de vídeo está congestionada. Se redujo la calidad.";
      case "relay_pressure":
        return "La ruta de retransmisión está congestionada. Se redujo la calidad.";
      case "relay_budget":
        return "Límite de retransmisión: calidad reducida";
    }
  },

  // The LIVE badge and Watch.
  liveBadge: "En directo",
  liveBadgeLabel: (name: string) => `${name} está en directo`,
  youAreSharing: "Estás compartiendo",
  startedSharing: (name: string) => `${name} empezó a compartir su pantalla`,
  watch: "Mirar",
  watchLabel: (name: string) => `Mirar la pantalla de ${name}`,
  watchingNow: (name: string) => `Mirando a ${name}`,
  stopWatching: "Dejar de mirar",
  stopWatchingLabel: (name: string) => `Dejar de mirar la pantalla de ${name}`,
  openStage: "Abrir la transmisión",

  // The stream stage.
  stageMeta: (width: number, height: number, frameRate: number) =>
    `${width} × ${height} · ${frameRate} fps`,
  connecting: "Conectando con la transmisión…",
  fullScreen: "Pantalla completa",
  exitFullScreen: "Salir de pantalla completa",
  streamVolume: "Volumen de la transmisión",
  streamVolumeValue: (percent: number) => `${percent}%`,
  muteStream: "Silenciar la transmisión",
  unmuteStream: "Activar el sonido de la transmisión",
  streamVolumeFailed: "No se pudo guardar el volumen de la transmisión.",
  dismissEnded: "Cerrar",
  viewerNotice: (notice: ViewerNotice): string => {
    switch (notice) {
      case "reconnecting":
        return "Reconectando con la transmisión…";
      case "catching_up":
        return "Mala conexión: poniéndose al día";
    }
  },
  watchEnded: (reason: MediaEndedReason): string => commandErrorMessage("en", "screen_watch_" + reason, "screenShare.watchEnded"),
  watchFailure: (code: string): string => commandErrorMessage("en", code, "screenShare.watchFailure"),
  streamEndedBeforeWatch: "La transmisión terminó antes de que pudieras mirarla",

  // A DM call's camera.
  camera: "Cámara",
  cameraOn: "Encender la cámara",
  cameraOff: "Apagar la cámara",
  flipCamera: "Cambiar de cámara",
  selfCameraLabel: "Tu cámara",
  cameraDenied: "Acceso a la cámara denegado",
  cameraFailed: "No se pudo iniciar la cámara",
  cameraNotAllowed: "No puedes encender una cámara aquí",
  cameraBackground: "Cámara apagada en segundo plano",
  cameraFallback: "Tu cámara elegida no está conectada. Se usa la cámara predeterminada.",

  // Settings > Voice.
  helpRelay: "Ayudar a retransmitir llamadas y transmisiones",
  helpRelayHint:
    "Pasa llamadas y transmisiones cuando tienes ancho de banda libre. Desactivado en modo privado.",
  helpRelayFailed: "No se pudo guardar ese ajuste.",
  // Drawing on a shared screen.
  draw: "Dibujar",
  drawAsked: "Solicitado…",
  drawPenOn: "Dejar de dibujar",
  drawPenOff: "Dibujar de nuevo",
  drawRequest: (name: string) => `${name} quiere dibujar en tu pantalla`,
  drawAllow: "Permitir",
  drawDecline: "Rechazar",
  drawDeclined: "Rechazaron tu solicitud para dibujar",
  drawExpired: "Nadie respondió a tu solicitud para dibujar",
  drawRevoked: "Ya no puedes dibujar en esta pantalla",
  drawStop: (name: string) => `Quitar a ${name} el permiso de dibujar`,
  drawLayer: "Dibujo en la pantalla compartida",
  // Who may draw on or control this device's shared screen.
  permissionsTitle: "Con permiso en tu pantalla",
  permissionDraw: "Puede dibujar",
  permissionControl: "Puede controlar",
  permissionStop: "Detener",
  // Remote control during a screen share.
  controlRequest: "Pedir el control",
  controlAsked: "Pedido…",
  controlStop: "Dejar el control",
  controlStopNamed: (name: string) => `Quitar el control a ${name}`,
  controlDeclined: "Rechazaron tu solicitud de control",
  controlExpired: "Nadie respondió a tu solicitud de control",
  controlRevoked: "Ya no puedes controlar esta pantalla",
  controlActive: (name: string) => `${name} tiene el control`,
  controlYou: "Tienes el control",
  controlLayer: "Estás controlando la pantalla compartida. Pulsa Escape dos veces para parar.",
  controlKeyboard: "Teclado",
  controlGlow: "Mostrar un resplandor mientras alguien controla",
  controlGlowHint:
    "Un borde suave marca la pantalla controlada. El botón Detener siempre queda visible.",
  controlRequestTitle: (name: string) =>
    `${name} quiere controlar tu ratón y tu teclado.`,
  controlRequestBody:
    "Tendrá acceso completo a tu escritorio en la pantalla compartida y podrá abrir allí cualquier app o ajuste, incluso con los atajos del sistema desactivados.",
  controlAllowShortcuts: "Permitir atajos del sistema",
  controlAllowShortcutsHint:
    "Tecla Windows, Alt+Tab y atajos del sistema parecidos. Desactivado por defecto.",
  controlContact: "En tus contactos",
  controlNotContact: "No está en tus contactos",
  controlAccountCode: (code: string) => `Código de cuenta ${code}`,
  controlUnverified: "El control remoto aún no está disponible en esta plataforma.",
  controlElevated: "Yappers se está ejecutando como administrador. Reinícialo normalmente para permitir el control.",
  controlCtrlAltDel: "No se puede enviar Ctrl+Alt+Supr.",
  controlAllow: "Permitir",
  controlDecline: "Rechazar",
  controlAccessibility:
    "Permite Yappers en Privacidad y seguridad → Accesibilidad y vuelve a pedirlo.",
  controlWayland: "El control aún no es compatible con Wayland.",
  controlFailed: "No se pudo responder a esa solicitud de control.",
  controlBlocked: (reason: "elevated" | "app_window"): string => reason === "elevated"
    ? "Una ventana de administrador no se puede controlar"
    : "Las ventanas de Yappers no se pueden controlar. Apártalas o cambia a otra ventana.",
  controlEnded: (reason:
    | "released"
    | "revoked"
    | "controller_left"
    | "idle"
    | "flood"
    | "app_locked"
    | "chat_locked"
    | "screen_locked"
    | "share_ended"
    | "replaced"
    | "hotkey"
    | "hook_lost"): string => {
    switch (reason) {
      case "released": return "El control terminó";
      case "revoked": return "Control detenido";
      case "controller_left": return "Quien controlaba se fue";
      case "idle": return "El control terminó tras 10 minutos sin actividad";
      case "flood": return "El control terminó: demasiadas entradas";
      case "app_locked": return "El control terminó: se bloqueó la app";
      case "chat_locked": return "El control terminó: se activó un bloqueo de chat";
      case "screen_locked": return "El control terminó: se bloqueó la pantalla";
      case "share_ended": return "El control terminó con la transmisión";
      case "replaced": return "Otra persona tomó el control";
      case "hook_lost": return "Control finalizado: los enlaces de entrada dejaron de responder";
      case "hotkey": return "El control terminó con el atajo de emergencia";
    }
  },
} as const;
