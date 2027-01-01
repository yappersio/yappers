import { commandErrorMessage } from "../../commandErrors";
// Panic and deadhand (test round 1, T44; Briar's panic button, GrapheneOS's duress PIN and Telegram's
// "delete my account if away for" are the models): Settings > Privacy's group, the dialog that turns a
// trigger on, changes it or turns it off (with its recovery-words check), the confirmations, and the
// panic prompt. A wipe erases this device only, which the words say wherever they could be read as the
// account's; they never claim a guarantee the app cannot keep (other people's copies, a solid-state
// drive's leftovers, the account's other devices).

export type DeadhandTriggerName = "panic" | "duress" | "inactivity";
export type DeadhandModeName = "on" | "change" | "off";

const TRIGGER_NAMES = {
  panic: "le raccourci panique",
  duress: "le mot de passe de contrainte",
  inactivity: "l'effacement après inactivité",
} as const;

/** "3 days", "1 day". */
function days(count: number): string {
  const plural = new Intl.PluralRules("fr-FR").select(count);
  return plural === "one" ? `${count} jour` : `${count} jours`;
}

export const deadhandMessages = {
  // Settings > Privacy > Panic and deadhand.
  settings: {
    groupTitle: "Panique et effacement automatique",
    groupDescription:
      "Supprime rapidement les données de Yappers sur cet appareil : par raccourci, second mot de passe ou après une absence.",
    // Phones have no system-wide shortcut, so their description leaves the panic shortcut out (#30).
    mobileGroupDescription:
      "Supprime les données de Yappers sur cet appareil : par second mot de passe ou après une absence.",
    unreadableTitle: "Impossible de lire ces réglages",
    unreadable: "Rien n'a été modifié. Réessaie dans un instant.",
    needsPasswordTitle: "Définis d'abord un mot de passe d'appli",
    needsPassword:
      "Ces options nécessitent un mot de passe d'appli. Le retirer les désactive.",
    // A trigger switch tapped without an app password says why, as a toast titled with the
    // trigger's group title that offers Set app password.
    needsPasswordFor: {
      panic: "Définis d'abord un mot de passe d'appli. Le raccourci panique ne fonctionne qu'avec un mot de passe d'appli.",
      duress: "Définis d'abord un mot de passe d'appli. Le mot de passe de contrainte ne fonctionne qu'avec un mot de passe d'appli.",
      inactivity: "Définis d'abord un mot de passe d'appli. L'effacement après inactivité ne fonctionne qu'avec un mot de passe d'appli.",
    },
    setPassword: "Définir un mot de passe d'appli",
    wipeTitle: "Un effacement est irréversible",
    wipe: "Supprime toutes les données de Yappers sur cet appareil. Les autres gardent leurs copies et tes autres appareils ne sont pas prévenus. Seuls tes mots de récupération ou un autre appareil permettent de les restaurer.",
    diskNote:
      "Non chiffrées sur le disque : un SSD peut garder des traces des données supprimées.",

    panicTitle: "Raccourci panique",
    panicDescription:
      "Appuie sur un raccourci n'importe où, puis saisis ton mot de passe d'appli : les données de Yappers sur cet appareil sont supprimées.",
    shortcutLabel: "Raccourci",
    shortcutChange: "Changer le raccourci",
    shortcutWorks: "Fonctionne dans toutes les applis.",
    shortcutUnavailable:
      "Ce raccourci ne fonctionne pas ; une autre appli l'utilise peut-être. Choisis-en un autre.",
    shortcutStarting: "Préparation du raccourci…",

    duressTitle: "Mot de passe de contrainte",
    duressDescription:
      "Un second mot de passe. Saisi au déverrouillage, il supprime silencieusement les données de Yappers sur cet appareil.",
    duressIsSet: "Défini",
    duressHidden: "Yappers ne le montre plus.",
    duressChange: "Changer le mot de passe",

    inactivityTitle: "Effacer après une absence",
    inactivityDescription:
      "Si tu n’utilises aucun compte sur cet appareil pendant cette durée, les données locales de ce compte seront supprimées.",
    inactivityLabel: "Effacer après",
    inactivityChange: "Changer la durée",
    inactivityOption: (count: number): string => days(count),
    inactivityDue: (when: string): string =>
      `Utilise un compte ici avant le ${when} pour garder les données de ce compte sur cet appareil.`,
    inactivityClock:
      "Le délai part de la dernière utilisation d’un compte ici. Reculer l’horloge peut empêcher la suppression.",

    done: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      const name = TRIGGER_NAMES[trigger];
      switch (mode) {
        case "on":
          return `${name[0]?.toUpperCase()}${name.slice(1)} est activé.`;
        case "change":
          return `${name[0]?.toUpperCase()}${name.slice(1)} a été modifié.`;
        case "off":
          return `${name[0]?.toUpperCase()}${name.slice(1)} est désactivé.`;
      }
    },
  },

  // The dialog behind each switch and Change button.
  dialog: {
    title: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      switch (mode) {
        case "on":
          return trigger === "panic"
            ? "Activer le raccourci panique"
            : trigger === "duress"
              ? "Activer le mot de passe de contrainte"
              : "Activer l'effacement après inactivité";
        case "change":
          return trigger === "panic"
            ? "Changer le raccourci panique"
            : trigger === "duress"
              ? "Changer le mot de passe de contrainte"
              : "Changer la durée d'inactivité";
        case "off":
          return trigger === "panic"
            ? "Désactiver le raccourci panique"
            : trigger === "duress"
              ? "Désactiver le mot de passe de contrainte"
              : "Désactiver l'effacement après inactivité";
      }
    },
    lead: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Yappers oublie le mot de passe de contrainte. Le saisir comptera alors comme un mot de passe erroné."
          : `Yappers arrête d'utiliser ${TRIGGER_NAMES[trigger]}. Rien n'est supprimé sur cet appareil.`;
      }
      switch (trigger) {
        case "panic":
          return "Choisis les touches qui ouvrent la demande d'effacement.";
        case "duress":
          return "Choisis un second mot de passe qui supprime silencieusement les données de Yappers sur cet appareil.";
        case "inactivity":
          return "Choisis après combien de temps sans utiliser de compte ici les données locales de ce compte seront supprimées.";
      }
    },
    submit: (mode: DeadhandModeName): string => {
      switch (mode) {
        case "on":
          return "Activer";
        case "change":
          return "Enregistrer";
        case "off":
          return "Désactiver";
      }
    },
    appPasswordLabel: "Mot de passe d'appli",
    appPasswordHint: "Confirme ce changement.",
    duressLabel: "Mot de passe de contrainte",
    duressRepeatLabel: "Répète le mot de passe de contrainte",
    showPassword: "Afficher le mot de passe",
    periodLabel: "Effacer après",
    shortcutLabel: "Raccourci",
    shortcutHint: "Inclus Ctrl, Alt ou Win pour que la frappe ne puisse pas le déclencher.",
    shortcutNeedsModifier: "Ajoute Ctrl, Alt ou Win à cette touche.",
    shortcutRecord: "Choisir un raccourci",
    shortcutRecording: "Appuie sur les touches… (Échap annule)",
    proofTitle: "Confirme tes mots de récupération",
    proofWordsLead:
      "Tu auras besoin de ces mots après un effacement. Saisis ceux demandés.",
    proofWord: (position: number): string => `Mot ${position}`,
    showWord: "Afficher le mot",
    proofUseDevice: "Utiliser un autre appareil",
    proofUseWords: "Utiliser les mots de récupération",
    proofDeviceLead:
      "Il te faudra un autre appareil pour restaurer. Nous allons en chercher un.",
    proofNoWordsLead:
      "Tes mots de récupération ne sont pas sur cet appareil, il te faudra donc un autre appareil pour restaurer.",
  },

  // The shared confirmation before a trigger is armed or cleared.
  confirm: {
    title: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      const name = TRIGGER_NAMES[trigger];
      return mode === "on" ? `Activer ${name} ?` : `Désactiver ${name} ?`;
    },
    description: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Le saisir comptera comme un mot de passe erroné."
          : "Rien n'est supprimé sur cet appareil.";
      }
      switch (trigger) {
        case "panic":
          return "Le raccourci suivi de ton mot de passe d'appli supprime les données de Yappers sur cet appareil. C'est irréversible.";
        case "duress":
          return "Le saisir au déverrouillage supprime silencieusement les données de Yappers sur cet appareil. C'est irréversible.";
        case "inactivity":
          return "Si tu n’utilises aucun compte ici à temps, les données locales de ce compte seront définitivement supprimées.";
      }
    },
    action: (mode: DeadhandModeName): string => (mode === "on" ? "Activer" : "Désactiver"),
    changed: "Ces réglages ont changé pendant ta décision. Rien n'a été modifié.",
  },

  // The panic prompt, in the look's own card.
  panic: {
    title: "Supprimer les données de Yappers sur cet appareil ?",
    lead: "Tout ce que Yappers garde ici est supprimé. C'est irréversible.",
    passwordLabel: "Mot de passe d'appli",
    wipe: "Supprimer les données",
    cancel: "Annuler",
    wiping: "Suppression des données de Yappers sur cet appareil. Yappers redémarre dans un instant.",
    turnedOff: "Le raccourci panique a été désactivé. Rien n'a été effacé.",
    shortcutFailed: (keys: string): string =>
      `Yappers n'a pas pu prendre le raccourci panique ${keys}. Une autre appli l'utilise peut-être.`,
  },

  // What a form's own check says before anything is sent.
  problem: (problem: string): string => {
    switch (problem) {
      case "password_empty":
        return "Saisis ton mot de passe d'appli.";
      case "password_too_long":
        return "Trop long. Utilise au maximum environ 1 000 caractères.";
      case "duress_empty":
        return "Saisis le mot de passe de contrainte.";
      case "duress_too_long":
        return "Trop long. Utilise au maximum environ 1 000 caractères.";
      case "duress_mismatch":
        return "Les deux mots de passe de contrainte ne sont pas identiques.";
      case "shortcut_missing":
        return "Choisis d'abord un raccourci.";
      case "shortcut_unchanged":
        return "C'est déjà le raccourci panique.";
      case "shortcut_voice":
        return "Appuyer pour parler utilise déjà cette combinaison. Choisis-en une autre.";
      case "shortcut_unavailable":
        return "Ce raccourci n'est pas disponible. Choisis-en un autre.";
      case "period_unchanged":
        return "C'est déjà cette durée.";
      case "proof_incomplete":
        return "Saisis les trois mots.";
      case "locked":
        return "Yappers est verrouillé. Déverrouille-le, puis réessaie.";
      case "stale":
        return "Ces réglages ont changé entre-temps. Rien n'a été modifié.";
      default:
        return "Yappers n'a pas pu le faire. Rien n'a été modifié.";
    }
  },

  // The refusals of the deadhand commands (the app password's own are in `lock.refusal`).
  refusal: (code: string): string => commandErrorMessage("fr", code, "deadhand.refusal"),
} as const;
