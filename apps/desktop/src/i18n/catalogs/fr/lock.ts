import { commandErrorMessage } from "../../commandErrors";
// The app password and the lock screen (test round 1, T30; Telegram Desktop's local passcode is the
// model): the lock screen and the startup prompt, the lock button, what a refused entry says, the
// call surfaces a locked app still shows, Settings > Privacy's app password group and onboarding's
// optional password step. A password protects this device only, which the words say wherever they
// could be read as the account's.

/** "1 second", "20 seconds"; a wait of a minute or more names both. */
function wait(minutes: number, seconds: number): string {
  const plural = new Intl.PluralRules("fr-FR");
  const minutePart = plural.select(minutes) === "one" ? `${minutes} minute` : `${minutes} minutes`;
  const secondPart = plural.select(seconds) === "one" ? `${seconds} seconde` : `${seconds} secondes`;
  if (minutes === 0) return secondPart;
  return seconds === 0 ? minutePart : `${minutePart} ${secondPart}`;
}

const STRENGTH = { weak: "Faible", fair: "Moyenne", good: "Bonne", strong: "Forte" } as const;

/** The panic and deadhand triggers (test round 1, T44), as a sentence names them. */
const TRIGGER_NAMES = {
  panic: "le raccourci panique",
  duress: "le mot de passe de contrainte",
  inactivity: "l'effacement après inactivité",
} as const;

/** "a", "a and b", "a, b and c". */
function nameList(names: readonly string[]): string {
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} et ${names[names.length - 1]}`;
}

export const lockMessages = {
  // The lock screen and the startup prompt.
  lockedTitle: "Yappers est verrouillé",
  startupTitle: "Bon retour",
  backgroundChange: "Changer l'arrière-plan du verrouillage",
  unnamedAccount: "Ton compte",
  passwordLabel: "Mot de passe",
  unlock: "Déverrouiller",
  // Content-free facts under the identity while the app is locked (#171).
  ambient: {
    active: "Yappers est actif",
    mirroring: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `Miroir de ${count} Space` : `Miroir de ${count} Spaces`;
    },
    holdingBackups: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one"
        ? `Garde la sauvegarde de ${count} ami`
        : `Garde les sauvegardes de ${count} amis`;
    },
    standardMode: "Connexion standard",
    privateMode: "Connexion privée",
  },
  capsLock: "Caps Lock est activé",
  waitOver: "Tu peux réessayer maintenant.",
  unreadableTitle: "Impossible de vérifier le verrouillage de l'appli",
  unreadableLead: "Rien n'est affiché tant que c'est impossible. Tes données sont inchangées.",

  // What a refused entry or command says; a wrong or backed-off entry adds the wait.
  refusal: (code: string): string => commandErrorMessage("fr", code, "lock.refusal"),
  retryIn: (minutes: number, seconds: number) => `Réessaie dans ${wait(minutes, seconds)}.`,

  // The lock button and its key.
  lockNow: "Verrouiller Yappers",
  lockFailed: "Impossible de verrouiller Yappers. Réessaie.",
  // Locking by hand while this device streams (issue #133): the lock ends the stream; a call goes on.
  liveConfirm: {
    title: "Verrouiller Yappers ?",
    description: (stream: "screen" | "camera", inCall: boolean): string =>
      `${stream === "camera" ? "Le verrouillage coupe ta caméra." : "Le verrouillage arrête ton partage."}${
        inCall ? " Ton appel continue derrière le verrouillage." : ""}`,
    action: "Verrouiller",
  },

  // What a locked app still shows of a call: never who is calling, or where.
  incomingCall: "Appel entrant",
  answerNeedsPassword: "Saisis ton mot de passe pour répondre.",
  accept: "Accepter",
  decline: "Refuser",
  inCall: "En appel",
  mute: "Couper le micro",
  unmute: "Activer le micro",
  hangUp: "Raccrocher",
  callEnded: "Cet appel s'est terminé avant que tu puisses répondre.",

  // The password fields shared by Settings and onboarding.
  fields: {
    currentLabel: "Mot de passe actuel",
    newLabel: "Nouveau mot de passe",
    repeatLabel: "Répète le mot de passe",
    showPassword: "Afficher le mot de passe",
    mismatch: "Les deux mots de passe ne sont pas identiques.",
    same: "Choisis un mot de passe différent de l'actuel.",
    strengthTitle: "Force du mot de passe",
    strengthLabel: (level: "weak" | "fair" | "good" | "strong") =>
      `Force du mot de passe : ${STRENGTH[level]}`,
    strengthHint: (level: "weak" | "fair" | "good" | "strong") => {
      switch (level) {
        case "weak":
          return "Faible. Utilise 12 caractères ou plus ; quelques mots sans rapport fonctionnent bien.";
        case "fair":
          return "Moyenne. Ajoute un autre mot pour la renforcer.";
        case "good":
          return "Bonne.";
        case "strong":
          return "Forte.";
      }
    },
    forgotTitle: "Il n'y a pas de réinitialisation",
    forgot:
      "Si tu l'oublies, il te faudra tes mots de récupération. Yappers ne peut pas le réinitialiser.",
    deviceOnly: "Protège uniquement cet appareil.",
  },

  // Settings > Privacy > App password.
  settings: {
    groupTitle: "Mot de passe de l'appli",
    groupDescriptionOffMobile: "Demande un mot de passe au démarrage de Yappers.",
    groupDescriptionOnMobile: "Yappers demande le mot de passe au démarrage.",
    protectsMobile: "Garde les autres personnes de cet appareil dehors. Ne protège pas un appareil piraté.",
    removeDescriptionMobile: "Yappers cesse de demander un mot de passe.",
    removeConfirmDescriptionMobile: "Toute personne utilisant cet appareil peut ouvrir Yappers.",
    idleDescriptionMobile: "Se verrouille après cette durée d'inutilisation, jamais pendant un appel ou un partage.",
    groupDescriptionOff:
      "Demande un mot de passe au démarrage. Verrouille à tout moment avec Ctrl+L.",
    groupDescriptionOn:
      "Demande le mot de passe au démarrage. Verrouille à tout moment avec Ctrl+L.",
    protects:
      "Garde les personnes devant ton ordinateur dehors, mais pas quelqu'un qui prend le contrôle de ta session.",
    setAction: "Définir un mot de passe",
    setDone: "Mot de passe défini.",
    changeTitle: "Changer le mot de passe",
    changeAction: "Changer le mot de passe",
    changeDone: "Mot de passe changé.",
    removeTitle: "Retirer le mot de passe",
    removeDescription:
      "Yappers cesse de demander un mot de passe.",
    removeAction: "Retirer le mot de passe",
    removeDone: "Mot de passe retiré.",
    removeConfirmTitle: "Retirer le mot de passe de l'appli ?",
    removeConfirmDescription:
      "Toute personne utilisant cet ordinateur peut ouvrir Yappers.",
    removeConfirmAction: "Retirer le mot de passe",
    removeConfirmDeadhand: (triggers: readonly ("panic" | "duress" | "inactivity")[]): string =>
      `Cela désactive aussi ${nameList(triggers.map((trigger) => TRIGGER_NAMES[trigger]))}, qui ont besoin du mot de passe.`,
    removeChanged: "Le mot de passe de l'appli a changé pendant ta décision. Rien n'a été retiré.",
    staleForm: "Le mot de passe de l'appli a changé entre-temps. Rien n'a été modifié.",
    lockNowAction: "Verrouiller maintenant",
    idleLabel: "Verrouillage automatique",
    idleDescription:
      "Après cette durée sans souris ni clavier, jamais pendant un appel ou un partage.",
    idleOption: (minutes: number): string => {
      if (minutes === 0) return "Jamais";
      if (minutes === 60) return "Après 1 heure";
      const plural = new Intl.PluralRules("fr-FR").select(minutes);
      return plural === "one" ? "Après 1 minute" : `Après ${minutes} minutes`;
    },
    idleSaveFailed: "Ce choix n'a pas pu être enregistré. Il s'applique jusqu'au redémarrage de Yappers.",
  },

  // Settings > Privacy > Lock: the three switches and their password check (phone; desktop shows
  // the first only).
  lockGroup: {
    title: "Verrouillage",
    askOnOpen: "Exiger un mot de passe à l'ouverture",
    biometric: "Utiliser l'empreinte ou le visage",
    callsRequireUnlock: "Déverrouiller pour répondre aux appels",
    reauthTitle: "Saisis ton mot de passe d'appli",
    reauthAction: "Confirmer",
    passwordLabel: "Mot de passe d'appli",
    needPassword: "Active d'abord « Exiger un mot de passe à l'ouverture ».",
    wrong: "Mot de passe erroné. Rien n'a été modifié.",
    throttled: "Trop de tentatives. Réessaie plus tard.",
    failed: "Impossible de modifier ça. Réessaie.",
    biometricOn: "Le déverrouillage par empreinte est activé.",
    biometricOff: "Le déverrouillage par empreinte est désactivé.",
    biometricCancelled: "Rien n'a été modifié.",
    biometricChanged: "Les empreintes ont changé sur ce téléphone. Saisis ton mot de passe d'appli et réactive l'option.",
    biometricLockout: "Trop de tentatives. Saisis ton mot de passe d'appli.",
    callsOn: "Les appels demandent le déverrouillage du téléphone.",
    callsOff: "Les appels peuvent être pris sur l'écran verrouillé.",
    promptTitle: "Déverrouiller Yappers",
    promptUsePassword: "Utiliser le mot de passe d'appli",
    unlockWithBiometric: "Utiliser l'empreinte",
  },

  // Onboarding's optional password step (create and import).
  onboarding: {
    title: "Protéger par un mot de passe",
    lead: "Facultatif. Yappers le demande au démarrage et quand tu le verrouilles.",
    laterNote: "Tu peux le définir, le changer ou le retirer plus tard dans Réglages > Confidentialité.",
    skip: "Passer pour l'instant",
    emptyHint: "Saisis un mot de passe, ou choisis Passer pour l'instant.",
  },
} as const;
