export const friendSafetyMessages = {
  verify: "Vérifier les mots de sécurité",
  title: "Mots de sécurité",
  tipLabel: "Ce que vérifient les mots de sécurité",
  tip: (name: string) =>
    `Compare les deux rangées de six mots avec ${name}. Si elles correspondent, personne n'a échangé la clé de son compte.`,
  yourWords: "Tes mots",
  friendWords: (name: string) => `Mots de ${name}`,
  intro: (name: string) =>
    `Cette vérification facultative permet de confirmer que tu parles bien à ${name} sur son appareil et que personne ne lit tes messages en secret. Comparez les deux lignes une fois en personne ou par appel audio ou vidéo. N’utilisez jamais cette conversation. Après confirmation, nous te préviendrons si sa clé change.`,
  match: "Ils correspondent, marquer comme vérifié",
  mismatch: "Ils ne correspondent pas",
  mismatchTitle: "Ne fais pas encore confiance à cette conversation",
  mismatchBody:
    "Les mots ne correspondent pas. Quelqu'un a peut-être échangé la clé de son compte. Vérifie comment tu as obtenu son code, et retire l'ami si tu n'es pas sûr.",
  close: "Fermer",
  verified: "Vérifié",
  verifiedBody: "Ces mots correspondaient. Tu peux les vérifier à nouveau quand tu veux.",
  removeVerification: "Retirer la vérification",
  loading: "Lecture des mots de sécurité…",
  loadFailed: "Les mots de sécurité n'ont pas pu être lus.",
  saveFailed: "Ce changement n'a pas été enregistré.",
};
