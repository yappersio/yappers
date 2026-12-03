import { commandErrorMessage } from "../../commandErrors";
// Catalog for the settings page's mailbox section (plan slice M07i, owner
// decision 58): which mailbox the account's HubCard names, what is in use
// now and why it differs from the choice, the refusals a change meets, and
// the test of a pasted route (test round 1, T39).

import type {
  MailboxTestError,
} from "../../../bridge/mailboxSettingsBridge";
import type { MailboxRouteTextError } from "../../../features/settings/mailboxSettingsModel";

export const mailboxMessages = {
  setupStatus: "Configuration",
  setUp: "Configurer",
  deliveryHealth: "Livraison hors ligne",
  health: {
    unknown: "Pas encore vérifiée",
    healthy: "Disponible",
    degraded: "La livraison peut prendre plus de temps",
    unavailable: "Indisponible pour l'instant",
  },
  signup: {
    label: "Configuration de ta boîte aux lettres",
    progress: "Configuration de ta boîte aux lettres… La première connexion peut prendre un peu plus de temps pendant que ton appareil effectue une petite vérification de sécurité.",
    busy: "La boîte aux lettres est occupée ; cela peut prendre une minute.",
  },
  section: "Boîte aux lettres",
  title: "Boîte aux lettres",
  description:
    "Garde les messages pendant que Yappers est fermé.",
  choicesLabel: "Choisis ta boîte aux lettres",
  operator: "Boîte aux lettres Yappers",
  recommended: "Recommandée",
  custom: "Une boîte aux lettres personnalisée",
  routeLabel: "Configuration de la boîte aux lettres (JSON)",
  routeError: (error: MailboxRouteTextError): string => {
    switch (error) {
      case "empty":
        return "Colle d'abord la route de la boîte aux lettres.";
      case "too_large":
        return "Cette route est trop volumineuse pour être une route de boîte aux lettres.";
      case "not_json":
        return "Ce n'est pas du JSON valide. Colle la route exactement telle que tu l'as reçue.";
      case "shape":
        return "Ce n'est pas une route de boîte aux lettres. Colle le fichier qu'on t'a donné tel quel.";
    }
  },
  test: "Tester",
  testing: "Test en cours…",
  answered: (time: string) => `La boîte aux lettres a répondu en ${time} ms.`,
  testFailed: (error: MailboxTestError, code?: string): string => commandErrorMessage("fr", code ?? "mailbox_test_" + error, "mailbox.testFailed"),
  checking: "Application de la configuration de la boîte aux lettres…",
  apply: "Appliquer",
  applied: "Réglages de la boîte aux lettres appliqués.",
  notSetUp: "Pas encore configurée",
  setupPending: "La configuration de la boîte aux lettres n'est pas terminée. Garde l'appli en ligne pour réessayer.",
  loadError: "Impossible de charger les réglages de la boîte aux lettres.",
  refusal: (code: string, graceEnds: string | null): string => commandErrorMessage("fr", code, "mailbox.refusal", graceEnds),
  switch: {
    advanced: "Avancé",
    change: "Changer de boîte aux lettres",
    account: "L'ID de ton compte",
    copy: "Copier l'ID du compte",
    copied: "ID du compte copié",
    choices: "Utiliser",
    operator: "Boîtes aux lettres Yappers",
    custom: "Mon serveur",
    mixed: "Mon serveur + une boîte aux lettres Yappers",
    recommend: "Recommandé pour un serveur personnel. C'est toi qui choisis.",
    main: "Ouvre ceci sur ton appareil principal pour changer ta boîte aux lettres.",
    route: "Colle le lien du serveur ou la configuration de la boîte aux lettres",
    check: "Vérifier la boîte aux lettres",
    checking: "Vérification…",
    review: "Vérifier le changement",
    probe: "La vérification peut créer une allocation et un test chiffré temporaire. Elle ne prévient pas tes amis.",
    labels: ["Identité du serveur", "Réponse du serveur", "Compte autorisé", "Compte accepté", "Test enregistré", "Test relu"],
    passed: "Réussi",
    failed: "Échec",
    pending: "Pas vérifié",
    checked: "Vérifié",
    invalid: "Colle le lien ou la configuration d'un seul serveur.",
    summary: "Tes amis seront invités à laisser les nouveaux messages dans ta nouvelle boîte aux lettres. Tes notifications de téléphone passeront par elle. Une boîte aux lettres erronée ou peu fiable peut empêcher les messages de t'atteindre. Si ta seule boîte aux lettres est en panne, les messages de tes amis attendent son retour ou que toi et ton ami soyez en ligne en même temps.",
    phrase: "Je sais ce que je fais",
    prompt: "Tape la phrase pour confirmer ce changement.",
    confirm: "Confirmer le changement de boîte aux lettres",
    requested: "Changement demandé. Les appareils hors ligne restent en attente.",
    error: "Le changement n'a pas pu continuer. Vérifie à nouveau la boîte aux lettres.",
    devicesPending: "appareils en attente. Ouvre Yappers dessus pour continuer.",
    reasons: {
      account_not_allowed: "Cette boîte aux lettres n'autorise pas ton compte. Ajoute l'ID de ton compte à sa liste d'autorisation, puis vérifie à nouveau.",
      full: "La boîte aux lettres est pleine.",
      identity: "La clé du serveur ne correspond pas à cette configuration.",
      check_failed: "La vérification de la boîte aux lettres a échoué.",
      check_too_soon: "Attends une minute avant de vérifier à nouveau cette boîte aux lettres.",
    },
    failures: ["La clé du serveur ne correspond pas à cette configuration.", "La boîte aux lettres n'a pas répondu.", "Cette boîte aux lettres n'autorise pas ton compte.", "Le serveur a refusé une allocation pour ton compte.", "La boîte aux lettres n'a pas enregistré le test.", "Le test enregistré n'a pas pu être relu."],
  },
} as const;
