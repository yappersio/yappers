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
  shareScreen: "Partager l'écran",
  panelLabel: "Partage d'écran",
  qualitySummary: (resolution: string, frameRate: number) => `${resolution} · ${frameRate} fps`,
  stop: "Arrêter",
  stopLabel: "Arrêter le partage de ton écran",
  changeSource: "Changer de source",
  changeSourceLabel: "Choisir un autre écran ou une autre fenêtre à partager",
  // The app's own source picker (Windows).
  chooseScreen: "Choisir un écran",
  chooseWindow: "Choisir une fenêtre",
  noScreens: "Aucun écran à partager trouvé.",
  noWindows: "Aucune fenêtre à partager. Ouvre d'abord l'appli que tu veux partager.",
  screenNumber: (number: number) => `Écran ${number}`,
  sourceMinimized: "Restaure la fenêtre pour la partager",
  shareBusy: "Tu partages déjà ton écran.",
  sourceSize: (width: number, height: number) => `${width}×${height}`,
  shareThis: "Partager",
  qualityLabel: "Qualité du flux",
  qualityHint: "Les changements s'appliquent en direct ; le flux continue.",
  previewLabel: "Aperçu de ce que tu partages",
  sharing: "Partage",
  showShareDetails: "Afficher les détails du partage",
  hideShareDetails: "Masquer les détails du partage",
  watchingShort: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} regarde` : `${count} regardent`;
  },
  watchingCount: (count: number) => {
    if (count === 0) return "Personne ne regarde encore";
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one" ? `${count} personne regarde` : `${count} personnes regardent`;
  },
  viewersLabel: "Qui regarde",
  viewersTitle: "Regardent ton écran",
  viewersEmpty: "Personne encore. Les autres dans l'appel peuvent appuyer sur Regarder.",
  viewersClose: "Fermer la liste des spectateurs",
  watchingInCall: "Regardent dans l'appel",
  stats: "Stats",
  statsClose: "Fermer les stats",
  statsEmpty: "Pas encore de chiffres ; ils arrivent toutes les 10 secondes.",
  statsUnknown: "–",
  statsEncoding: (encoding: number) => (encoding === 0 ? "Principal" : "Bas"),
  statsCapture: (fps: number, delivered: string, asked: string) =>
    `Capture ${fps} fps · ${delivered} (demandé ${asked})`,
  statsEncode: (fps: number, repeated: number, ms: string) =>
    `Encodage ${fps} fps (${repeated} répétées) · ${ms} ms`,
  statsSent: (fps: number) => `${fps} fps envoyés`,
  nativeCapture: "Capture d'écran intégrée",
  nativeCaptureHint:
    "Partage les fenêtres et les jeux en douceur. Désactive-la si le partage d'écran échoue sur cet ordinateur.",
  nativeCaptureFailed: "Impossible de changer le réglage. Réessaie.",
  statsPathPage: "Capture : dans la page de l'appli",
  statsPathNative: (way: "monitor" | "crop" | "window", encoder: "hardware" | "software") =>
    `Capture : intégrée, ${
      way === "monitor" ? "écran entier" : way === "crop" ? "fenêtre découpée de son écran" : "fenêtre"
    } · encodeur ${encoder === "hardware" ? "GPU" : "logiciel"}`,
  statsBitrate: (mbit: string, bpp: string) => `Débit ${mbit} Mbit/s · ${bpp} bpp`,
  statsKeyframes: (count: number) => `Images clés ${count}`,
  statsDropped: (total: number, encoder: number, pipeline: number, host: number) =>
    `Abandonnées ${total} (encodeur ${encoder}, pipeline ${pipeline}, hôte ${host})`,

  // The Go Live modal.
  goLiveTitle: "Go Live",
  goLiveIn: (place: string) => `Partage ton écran avec tout le monde dans ${place}.`,
  goLiveWith: (name: string) => `Partage ton écran avec ${name}.`,
  goLiveHere: "Partage ton écran avec tout le monde dans cet appel.",
  whatToShare: "Quoi partager",
  screen: "Écran",
  screenDescription: "Tout ce qui est sur un de tes écrans",
  window: "Fenêtre",
  windowDescription: "Juste la fenêtre d'une appli",
  screenOrWindow: "Écran ou fenêtre",
  screenOrWindowDescription: "Ensuite, ton système demande lequel",
  windowTipLead: "Partager une fenêtre",
  windowTipLabel: "Partager une fenêtre",
  windowTip:
    "Une fenêtre couverte ou réduite peut se mettre à jour lentement. Garde-la visible, ou partage tout ton écran.",
  videoDevice: "Périphérique vidéo",
  videoDeviceDescription: "Ce qu'envoie une caméra ou OBS",
  videoDeviceTipLead: "Périphérique à diffuser",
  videoDeviceTipLabel: "À propos des périphériques vidéo",
  videoDeviceTip: "Une caméra ou une caméra virtuelle, par exemple OBS Virtual Camera.",
  deviceLabel: "Périphérique",
  deviceUnnamed: (place: number) => `Caméra ${place}`,
  noVideoDevice: "Aucun périphérique vidéo trouvé",
  resolution: "Résolution",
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
        return "Source";
    }
  },
  frameRate: "Images par seconde",
  frameRateName: (frameRate: number) => `${frameRate} fps`,
  bestFor: "Idéal pour",
  smoothMotion: "Mouvements fluides",
  sharpText: "Texte net",
  directViewers: (count: number) => {
    const plural = new Intl.PluralRules("fr-FR").select(count);
    return plural === "one"
      ? "Ta connexion alimente 1 spectateur directement à cette qualité."
      : `Ta connexion alimente environ ${count} spectateurs directement à cette qualité.`;
  },
  directViewersMore: "Au-delà, tout le monde regarde via les autres spectateurs.",
  directViewersNone:
    "Ta connexion ne peut pas diffuser à cette qualité. Choisis-en une plus basse.",
  privacyMode: "Mode privé : moins de spectateurs",
  privacyModeHint:
    "Relais uniquement, donc jusqu'à 1080p à 30 fps.",
  onlyThisCall: "Seules les personnes de cet appel peuvent regarder.",
  pickerNextDevice: "Le flux démarre avec l'appareil que tu as choisi.",
  pickerNextSystem: "Ensuite, ton système demande quel écran ou quelle fenêtre partager.",
  pickerNextScreen: "Ensuite, ton système demande quel écran partager.",
  pickerNextWindow: "Ensuite, ton système demande quelle fenêtre partager.",
  includeSound: "Inclure le son",
  includeSoundHint: "Tout l'audio de l'ordinateur sauf Yappers",
  goLive: "Go Live",
  goLiveWorking: "En attente de ton choix…",
  noQualityOffered: "Cet appareil ne peut pas encoder de vidéo pour le partage.",
  loadingSettings: "Vérification de ce que cet appareil peut partager…",

  // Going live, changing the source or the quality: what went wrong.
  startFailure: (reason: "unsupported" | "capture_failed" | "backend", code: string): string => {
    if (reason === "unsupported") {
      return "Cet appareil ne peut pas partager à cette qualité. Choisis-en une plus basse.";
    }
    if (reason === "capture_failed") {
      return "Impossible de capturer ton écran. Autorise l'enregistrement de l'écran pour Yappers dans les réglages système.";
    }
    return commandErrorMessage("fr", code, "screenShare.startFailure");
  },
  changeSourceFailed: "La nouvelle source n'a pas pu être partagée. Ton flux continue avec l'ancienne.",
  // macOS refused the capture (SS8).
  captureDenied: "Autorise Yappers dans Réglages Système > Confidentialité > Enregistrement de l'écran.",
  deviceDenied: "Autorise l'accès à la caméra pour Yappers dans les réglages système.",
  deviceFailed: "Impossible d'ouvrir ce périphérique vidéo. Ferme les autres applis qui l'utilisent, ou choisis-en un autre.",
  openSettings: "Ouvrir les réglages",
  soundBlocked: "Les spectateurs n'ont pas de son. Autorise l'enregistrement de l'audio système dans les réglages système.",
  qualityFailed: "Cette qualité n'est pas disponible pendant que tu diffuses.",
  soundFailed: "Le son n'a pas pu être changé. Ton flux continue comme avant.",

  // The sharer is told why a stream stopped (a stop by the person, or leaving the call, is not news).
  shareEnded: (reason: Exclude<ShareEndedReason, "stopped" | "call_left">): string => commandErrorMessage("fr", "screen_share_ended_" + reason, "screenShare.shareEnded"),
  shareNotice: (notice: ShareNotice): string => {
    switch (notice) {
      case "capture_limited":
        return "La capture ou l’encodage ralentit sur cet appareil.";
      case "viewer_skips":
        return "Un spectateur a signalé des images manquées. Qualité réduite.";
      case "path_pressure":
        return "Le trajet vidéo est saturé. Qualité réduite.";
      case "relay_pressure":
        return "Le trajet via le relais est saturé. Qualité réduite.";
      case "relay_budget":
        return "Limite du relais : qualité réduite";
    }
  },

  // The LIVE badge and Watch.
  liveBadge: "Live",
  liveBadgeLabel: (name: string) => `${name} est en direct`,
  youAreSharing: "Tu partages",
  startedSharing: (name: string) => `${name} a commencé à partager son écran`,
  watch: "Regarder",
  watchLabel: (name: string) => `Regarder l'écran de ${name}`,
  watchingNow: (name: string) => `Tu regardes ${name}`,
  stopWatching: "Arrêter de regarder",
  stopWatchingLabel: (name: string) => `Arrêter de regarder l'écran de ${name}`,
  openStage: "Ouvrir le flux",

  // The stream stage.
  stageMeta: (width: number, height: number, frameRate: number) =>
    `${width} × ${height} · ${frameRate} fps`,
  connecting: "Connexion au flux…",
  fullScreen: "Plein écran",
  exitFullScreen: "Quitter le plein écran",
  streamVolume: "Volume du flux",
  streamVolumeValue: (percent: number) => `${percent} %`,
  muteStream: "Couper le son du flux",
  unmuteStream: "Rétablir le son du flux",
  streamVolumeFailed: "Impossible d'enregistrer le volume du flux.",
  dismissEnded: "Fermer",
  viewerNotice: (notice: ViewerNotice): string => {
    switch (notice) {
      case "reconnecting":
        return "Reconnexion au flux…";
      case "catching_up":
        return "Connexion faible : rattrapage";
    }
  },
  watchEnded: (reason: MediaEndedReason): string => commandErrorMessage("fr", "screen_watch_" + reason, "screenShare.watchEnded"),
  watchFailure: (code: string): string => commandErrorMessage("fr", code, "screenShare.watchFailure"),
  streamEndedBeforeWatch: "Le flux s'est terminé avant que tu puisses regarder",

  // A DM call's camera.
  camera: "Caméra",
  cameraOn: "Activer la caméra",
  cameraOff: "Couper la caméra",
  flipCamera: "Changer de caméra",
  selfCameraLabel: "Ta caméra",
  cameraDenied: "Accès à la caméra refusé",
  cameraFailed: "La caméra n'a pas pu démarrer",
  cameraNotAllowed: "Tu ne peux pas activer de caméra ici",
  cameraBackground: "Caméra coupée en arrière-plan",
  cameraFallback: "Ta caméra choisie n'est pas connectée. Utilisation de la caméra par défaut.",

  // Settings > Voice.
  helpRelay: "Aider à relayer les appels et les flux",
  helpRelayHint:
    "Fait passer les appels et les flux quand tu as de la bande passante en trop. Désactivé en mode privé.",
  helpRelayFailed: "Impossible d'enregistrer ce réglage.",
  // Drawing on a shared screen.
  draw: "Dessiner",
  drawAsked: "Demandé…",
  drawPenOn: "Arrêter de dessiner",
  drawPenOff: "Dessiner à nouveau",
  drawRequest: (name: string) => `${name} veut dessiner sur ton écran`,
  drawAllow: "Autoriser",
  drawDecline: "Refuser",
  drawDeclined: "Ta demande de dessin a été refusée",
  drawExpired: "Personne n'a répondu à ta demande de dessin",
  drawRevoked: "Tu ne peux plus dessiner sur cet écran",
  drawStop: (name: string) => `Retirer le dessin à ${name}`,
  drawLayer: "Dessin sur l'écran partagé",
  // Who may draw on or control this device's shared screen.
  permissionsTitle: "Autorisés sur ton écran",
  permissionDraw: "Peut dessiner",
  permissionControl: "Peut contrôler",
  permissionStop: "Arrêter",
  // Remote control during a screen share.
  controlRequest: "Demander le contrôle",
  controlAsked: "Demandé…",
  controlStop: "Rendre le contrôle",
  controlStopNamed: (name: string) => `Retirer le contrôle à ${name}`,
  controlDeclined: "Ta demande de contrôle a été refusée",
  controlExpired: "Personne n'a répondu à ta demande de contrôle",
  controlRevoked: "Tu ne peux plus contrôler cet écran",
  controlActive: (name: string) => `${name} a le contrôle`,
  controlYou: "Tu as le contrôle",
  controlLayer: "Tu contrôles l'écran partagé. Appuie deux fois sur Échap pour arrêter.",
  controlKeyboard: "Clavier",
  controlGlow: "Afficher un halo quand quelqu'un contrôle",
  controlGlowHint:
    "Une bordure douce marque l'écran contrôlé. Le bouton Arrêter reste toujours visible.",
  controlRequestTitle: (name: string) =>
    `${name} veut contrôler ta souris et ton clavier.`,
  controlRequestBody:
    "Cette personne aura un accès complet à ton bureau sur l'écran partagé et pourra y ouvrir n'importe quelle app ou réglage, même avec les raccourcis système désactivés.",
  controlAllowShortcuts: "Autoriser les raccourcis système",
  controlAllowShortcutsHint:
    "Touche Windows, Alt+Tab et raccourcis système similaires. Désactivé par défaut.",
  controlContact: "Dans vos contacts",
  controlNotContact: "Pas dans vos contacts",
  controlAccountCode: (code: string) => `Code du compte ${code}`,
  controlUnverified: "Le contrôle à distance n'est pas encore disponible sur cette plateforme.",
  controlElevated: "Yappers s'exécute en tant qu'administrateur. Redémarrez-le normalement pour autoriser le contrôle.",
  controlCtrlAltDel: "Ctrl+Alt+Suppr ne peut pas être envoyé.",
  controlAllow: "Autoriser",
  controlDecline: "Refuser",
  controlAccessibility:
    "Autorise Yappers dans Confidentialité et sécurité → Accessibilité, puis redemande.",
  controlWayland: "Le contrôle n'est pas encore pris en charge sous Wayland.",
  controlFailed: "Impossible de répondre à cette demande de contrôle.",
  controlBlocked: (reason: "elevated" | "app_window"): string => reason === "elevated"
    ? "Une fenêtre administrateur ne peut pas être contrôlée"
    : "Les fenêtres de Yappers ne peuvent pas être contrôlées. Déplace-les ou passe à une autre fenêtre.",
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
      case "released": return "Contrôle terminé";
      case "revoked": return "Contrôle arrêté";
      case "controller_left": return "La personne qui contrôlait est partie";
      case "idle": return "Contrôle terminé après 10 minutes sans action";
      case "flood": return "Contrôle terminé : trop d'actions";
      case "app_locked": return "Contrôle terminé : l'app a été verrouillée";
      case "chat_locked": return "Contrôle terminé : un verrou de discussion s'est activé";
      case "screen_locked": return "Contrôle terminé : l'écran a été verrouillé";
      case "share_ended": return "Contrôle terminé avec le stream";
      case "replaced": return "Une autre personne a pris le contrôle";
      case "hook_lost": return "Contrôle terminé : les hooks d'entrée ne répondent plus";
      case "hotkey": return "Contrôle terminé avec le raccourci d'urgence";
    }
  },
} as const;
