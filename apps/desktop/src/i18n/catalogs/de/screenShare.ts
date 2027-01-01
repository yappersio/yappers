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
  shareScreen: "Bildschirm teilen",
  panelLabel: "Bildschirmfreigabe",
  qualitySummary: (resolution: string, frameRate: number) => `${resolution} · ${frameRate} fps`,
  stop: "Stopp",
  stopLabel: "Bildschirmfreigabe beenden",
  changeSource: "Quelle ändern",
  changeSourceLabel: "Anderen Bildschirm oder anderes Fenster zum Teilen wählen",
  // The app's own source picker (Windows).
  chooseScreen: "Bildschirm auswählen",
  chooseWindow: "Fenster auswählen",
  noScreens: "Kein Bildschirm zum Teilen gefunden.",
  noWindows: "Kein Fenster zum Teilen. Öffne zuerst die App, die du teilen möchtest.",
  screenNumber: (number: number) => `Bildschirm ${number}`,
  sourceMinimized: "Stelle das Fenster zuerst wieder her",
  shareBusy: "Du teilst deinen Bildschirm bereits.",
  sourceSize: (width: number, height: number) => `${width}×${height}`,
  shareThis: "Teilen",
  qualityLabel: "Stream-Qualität",
  qualityHint: "Änderungen gelten sofort; der Stream läuft weiter.",
  previewLabel: "Vorschau dessen, was du teilst",
  sharing: "Wird geteilt",
  showShareDetails: "Freigabedetails anzeigen",
  hideShareDetails: "Freigabedetails ausblenden",
  watchingShort: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 schaut zu" : `${count} schauen zu`;
  },
  watchingCount: (count: number) => {
    if (count === 0) return "Noch schaut niemand zu";
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one" ? "1 Person schaut zu" : `${count} Personen schauen zu`;
  },
  viewersLabel: "Wer zuschaut",
  viewersTitle: "Zuschauer",
  viewersEmpty: "Noch niemand. Andere im Anruf können auf Zuschauen tippen.",
  viewersClose: "Liste der Zuschauer schließen",
  watchingInCall: "Zuschauen im Anruf",
  stats: "Statistik",
  statsClose: "Statistik schließen",
  statsEmpty: "Noch keine Zahlen; sie kommen alle 10 Sekunden.",
  statsUnknown: "–",
  statsEncoding: (encoding: number) => (encoding === 0 ? "Haupt" : "Niedrig"),
  statsCapture: (fps: number, delivered: string, asked: string) =>
    `Aufnahme ${fps} fps · ${delivered} (angefragt ${asked})`,
  statsEncode: (fps: number, repeated: number, ms: string) =>
    `Kodierung ${fps} fps (${repeated} wiederholt) · ${ms} ms`,
  statsSent: (fps: number) => `Gesendet ${fps} fps`,
  nativeCapture: "Eingebaute Bildschirmaufnahme",
  nativeCaptureHint:
    "Teilt Fenster und Spiele flüssig. Schalte sie aus, wenn das Teilen deines Bildschirms auf diesem Computer fehlschlägt.",
  nativeCaptureFailed: "Die Einstellung konnte nicht geändert werden. Versuche es erneut.",
  statsPathPage: "Aufnahme: in der Seite der App",
  statsPathNative: (way: "monitor" | "crop" | "window", encoder: "hardware" | "software") =>
    `Aufnahme: eingebaut, ${
      way === "monitor" ? "ganzer Bildschirm" : way === "crop" ? "Fensterausschnitt aus dem Bildschirm" : "Fenster"
    } · ${encoder === "hardware" ? "GPU" : "Software"}-Encoder`,
  statsBitrate: (mbit: string, bpp: string) => `Bitrate ${mbit} Mbit/s · ${bpp} bpp`,
  statsKeyframes: (count: number) => `Keyframes ${count}`,
  statsDropped: (total: number, encoder: number, pipeline: number, host: number) =>
    `${total} verworfen (Encoder ${encoder}, Pipeline ${pipeline}, Host ${host})`,

  // The Go Live modal.
  goLiveTitle: "Go Live",
  goLiveIn: (place: string) => `Teile deinen Bildschirm mit allen in ${place}.`,
  goLiveWith: (name: string) => `Teile deinen Bildschirm mit ${name}.`,
  goLiveHere: "Teile deinen Bildschirm mit allen in diesem Anruf.",
  whatToShare: "Was du teilst",
  screen: "Bildschirm",
  screenDescription: "Alles auf einem deiner Displays",
  window: "Fenster",
  windowDescription: "Nur das Fenster einer App",
  screenOrWindow: "Bildschirm oder Fenster",
  screenOrWindowDescription: "Als Nächstes fragt dein System, welches",
  windowTipLead: "Ein Fenster teilen",
  windowTipLabel: "Ein Fenster teilen",
  windowTip:
    "Ein verdecktes oder minimiertes Fenster wird möglicherweise langsam aktualisiert. Halte es sichtbar oder teile deinen ganzen Bildschirm.",
  videoDevice: "Videogerät",
  videoDeviceDescription: "Was eine Kamera oder OBS sendet",
  videoDeviceTipLead: "Gerät für den Stream",
  videoDeviceTipLabel: "Über Videogeräte",
  videoDeviceTip: "Eine Kamera oder eine virtuelle Kamera, z. B. OBS Virtual Camera.",
  deviceLabel: "Gerät",
  deviceUnnamed: (place: number) => `Kamera ${place}`,
  noVideoDevice: "Kein Videogerät gefunden",
  resolution: "Auflösung",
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
        return "Quelle";
    }
  },
  frameRate: "Bildrate",
  frameRateName: (frameRate: number) => `${frameRate} fps`,
  bestFor: "Am besten für",
  smoothMotion: "Flüssige Bewegung",
  sharpText: "Scharfer Text",
  directViewers: (count: number) => {
    const plural = new Intl.PluralRules("de-DE").select(count);
    return plural === "one"
      ? "Deine Verbindung versorgt 1 Zuschauer direkt in dieser Qualität."
      : `Deine Verbindung versorgt etwa ${count} Zuschauer direkt in dieser Qualität.`;
  },
  directViewersMore: "Alle darüber hinaus schauen über andere Zuschauer zu.",
  directViewersNone:
    "Deine Verbindung kann in dieser Qualität nicht streamen. Wähle eine niedrigere.",
  privacyMode: "Privater Modus: weniger Zuschauer",
  privacyModeHint:
    "Nur über Relays, daher bis 1080p bei 30 fps.",
  onlyThisCall: "Nur Personen in diesem Anruf können zuschauen.",
  pickerNextDevice: "Der Stream startet mit dem gewählten Gerät.",
  pickerNextSystem: "Als Nächstes fragt dein System, welchen Bildschirm oder welches Fenster du teilen möchtest.",
  pickerNextScreen: "Als Nächstes fragt dein System, welchen Bildschirm du teilen möchtest.",
  pickerNextWindow: "Als Nächstes fragt dein System, welches Fenster du teilen möchtest.",
  includeSound: "Ton einschließen",
  includeSoundHint: "Alle Computertöne außer Yappers",
  goLive: "Go Live",
  goLiveWorking: "Warte auf deine Auswahl…",
  noQualityOffered: "Dieses Gerät kann kein Video zum Teilen kodieren.",
  loadingSettings: "Es wird geprüft, was dieses Gerät teilen kann…",

  // Going live, changing the source or the quality: what went wrong.
  startFailure: (reason: "unsupported" | "capture_failed" | "backend", code: string): string => {
    if (reason === "unsupported") {
      return "Dieses Gerät kann in dieser Qualität nicht teilen. Wähle eine niedrigere.";
    }
    if (reason === "capture_failed") {
      return "Dein Bildschirm konnte nicht aufgenommen werden. Erlaube Yappers die Bildschirmaufnahme in den Systemeinstellungen.";
    }
    return commandErrorMessage("de", code, "screenShare.startFailure");
  },
  changeSourceFailed: "Die neue Quelle konnte nicht geteilt werden. Dein Stream läuft mit der alten weiter.",
  // macOS refused the capture (SS8).
  captureDenied: "Erlaube Yappers unter Systemeinstellungen > Datenschutz > Bildschirmaufnahme.",
  deviceDenied: "Erlaube Yappers den Kamerazugriff in deinen Systemeinstellungen.",
  deviceFailed: "Dieses Videogerät konnte nicht geöffnet werden. Schließe andere Apps, die es verwenden, oder wähle ein anderes.",
  openSettings: "Einstellungen öffnen",
  soundBlocked: "Zuschauer bekommen keinen Ton. Erlaube die Aufnahme von Systemaudio in den Systemeinstellungen.",
  qualityFailed: "Diese Qualität ist während deines Streams nicht verfügbar.",
  soundFailed: "Der Ton konnte nicht geändert werden. Dein Stream läuft wie zuvor weiter.",

  // The sharer is told why a stream stopped (a stop by the person, or leaving the call, is not news).
  shareEnded: (reason: Exclude<ShareEndedReason, "stopped" | "call_left">): string => commandErrorMessage("de", "screen_share_ended_" + reason, "screenShare.shareEnded"),
  shareNotice: (notice: ShareNotice): string => {
    switch (notice) {
      case "capture_limited":
        return "Auf diesem Gerät stockt die Aufnahme oder Kodierung.";
      case "viewer_skips":
        return "Ein Zuschauer meldet übersprungene Bilder. Qualität reduziert.";
      case "path_pressure":
        return "Der Videoübertragungsweg ist überlastet. Qualität reduziert.";
      case "relay_pressure":
        return "Der Weg über das Relay ist überlastet. Qualität reduziert.";
      case "relay_budget":
        return "Relay-Limit: Qualität verringert";
    }
  },

  // The LIVE badge and Watch.
  liveBadge: "Live",
  liveBadgeLabel: (name: string) => `${name} ist live`,
  youAreSharing: "Du teilst",
  startedSharing: (name: string) => `${name} teilt jetzt den Bildschirm`,
  watch: "Zuschauen",
  watchLabel: (name: string) => `Bildschirm von ${name} ansehen`,
  watchingNow: (name: string) => `Du siehst ${name} zu`,
  stopWatching: "Zuschauen beenden",
  stopWatchingLabel: (name: string) => `${name} nicht mehr zusehen`,
  openStage: "Stream öffnen",

  // The stream stage.
  stageMeta: (width: number, height: number, frameRate: number) =>
    `${width} × ${height} · ${frameRate} fps`,
  connecting: "Verbindung zum Stream…",
  fullScreen: "Vollbild",
  exitFullScreen: "Vollbild verlassen",
  streamVolume: "Stream-Lautstärke",
  streamVolumeValue: (percent: number) => `${percent} %`,
  muteStream: "Stream stummschalten",
  unmuteStream: "Stream-Ton an",
  streamVolumeFailed: "Die Stream-Lautstärke konnte nicht gespeichert werden.",
  dismissEnded: "Schließen",
  viewerNotice: (notice: ViewerNotice): string => {
    switch (notice) {
      case "reconnecting":
        return "Verbindung zum Stream wird wiederhergestellt…";
      case "catching_up":
        return "Schlechte Verbindung: wird aufgeholt";
    }
  },
  watchEnded: (reason: MediaEndedReason): string => commandErrorMessage("de", "screen_watch_" + reason, "screenShare.watchEnded"),
  watchFailure: (code: string): string => commandErrorMessage("de", code, "screenShare.watchFailure"),
  streamEndedBeforeWatch: "Der Stream endete, bevor du zuschauen konntest",

  // A DM call's camera.
  camera: "Kamera",
  cameraOn: "Kamera einschalten",
  cameraOff: "Kamera ausschalten",
  flipCamera: "Kamera wechseln",
  selfCameraLabel: "Deine Kamera",
  cameraDenied: "Kamerazugriff verweigert",
  cameraFailed: "Die Kamera konnte nicht starten",
  cameraNotAllowed: "Hier kannst du keine Kamera einschalten",
  cameraBackground: "Kamera im Hintergrund ausgeschaltet",
  cameraFallback: "Deine gewählte Kamera ist nicht verbunden. Die Standardkamera wird verwendet.",

  // Settings > Voice.
  helpRelay: "Relay-Anrufe und -Streams unterstützen",
  helpRelayHint:
    "Leitet Anrufe und Streams weiter, wenn du freie Bandbreite hast. Im privaten Modus aus.",
  helpRelayFailed: "Diese Einstellung konnte nicht gespeichert werden.",
  // Drawing on a shared screen.
  draw: "Zeichnen",
  drawAsked: "Angefragt…",
  drawPenOn: "Zeichnen beenden",
  drawPenOff: "Wieder zeichnen",
  drawRequest: (name: string) => `${name} möchte auf deinem Bildschirm zeichnen`,
  drawAllow: "Erlauben",
  drawDecline: "Ablehnen",
  drawDeclined: "Deine Zeichenanfrage wurde abgelehnt",
  drawExpired: "Niemand hat auf deine Zeichenanfrage geantwortet",
  drawRevoked: "Du kannst auf diesem Bildschirm nicht mehr zeichnen",
  drawStop: (name: string) => `${name} das Zeichnen entziehen`,
  drawLayer: "Zeichnen auf dem geteilten Bildschirm",
  // Who may draw on or control this device's shared screen.
  permissionsTitle: "Auf deinem Bildschirm erlaubt",
  permissionDraw: "Darf zeichnen",
  permissionControl: "Darf steuern",
  permissionStop: "Beenden",
  // Remote control during a screen share.
  controlRequest: "Steuerung anfragen",
  controlAsked: "Angefragt…",
  controlStop: "Steuerung beenden",
  controlStopNamed: (name: string) => `${name} die Steuerung entziehen`,
  controlDeclined: "Deine Anfrage zur Steuerung wurde abgelehnt",
  controlExpired: "Niemand hat auf deine Anfrage zur Steuerung geantwortet",
  controlRevoked: "Du kannst diesen Bildschirm nicht mehr steuern",
  controlActive: (name: string) => `${name} steuert`,
  controlYou: "Du steuerst gerade",
  controlLayer: "Du steuerst den geteilten Bildschirm. Zum Beenden zweimal Escape drücken.",
  controlKeyboard: "Tastatur",
  controlGlow: "Leuchten anzeigen, während jemand steuert",
  controlGlowHint:
    "Ein sanfter Rahmen markiert den gesteuerten Bildschirm. Die Beenden-Schaltfläche bleibt immer sichtbar.",
  controlRequestTitle: (name: string) =>
    `${name} möchte deine Maus und Tastatur steuern.`,
  controlRequestBody:
    "Sie haben vollen Zugriff auf deinen Desktop auf dem geteilten Bildschirm und können dort jede App und Einstellung öffnen, auch wenn Systemkürzel aus sind.",
  controlAllowShortcuts: "Systemkürzel erlauben",
  controlAllowShortcutsHint:
    "Windows-Taste, Alt+Tab und ähnliche Systemkürzel. Standardmäßig aus.",
  controlContact: "In deinen Kontakten",
  controlNotContact: "Nicht in deinen Kontakten",
  controlAccountCode: (code: string) => `Kontocode ${code}`,
  controlUnverified: "Fernsteuerung ist auf dieser Plattform noch nicht verfügbar.",
  controlElevated: "Yappers läuft als Administrator. Starte es normal neu, um Steuerung zu erlauben.",
  controlCtrlAltDel: "Strg+Alt+Entf kann nicht gesendet werden.",
  controlAllow: "Erlauben",
  controlDecline: "Ablehnen",
  controlAccessibility:
    "Erlaube Yappers unter Datenschutz & Sicherheit → Bedienungshilfen und frag dann erneut an.",
  controlWayland: "Steuerung wird unter Wayland noch nicht unterstützt.",
  controlFailed: "Diese Anfrage zur Steuerung konnte nicht beantwortet werden.",
  controlBlocked: (reason: "elevated" | "app_window"): string => reason === "elevated"
    ? "Ein Administratorfenster lässt sich nicht steuern"
    : "Yappers-Fenster lassen sich nicht steuern. Schieb sie zur Seite oder wechsle zu einem anderen Fenster.",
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
      case "released": return "Steuerung beendet";
      case "revoked": return "Steuerung gestoppt";
      case "controller_left": return "Die steuernde Person ist gegangen";
      case "idle": return "Steuerung nach 10 Minuten ohne Eingabe beendet";
      case "flood": return "Steuerung beendet: zu viele Eingaben";
      case "app_locked": return "Steuerung beendet: Die App wurde gesperrt";
      case "chat_locked": return "Steuerung beendet: Eine Chatsperre wurde aktiv";
      case "screen_locked": return "Steuerung beendet: Der Bildschirm wurde gesperrt";
      case "share_ended": return "Steuerung mit dem Stream beendet";
      case "replaced": return "Eine andere Person hat die Steuerung übernommen";
      case "hook_lost": return "Steuerung beendet: Die Eingabe-Hooks reagieren nicht mehr";
      case "hotkey": return "Steuerung mit dem Notfallkürzel beendet";
    }
  },
} as const;
