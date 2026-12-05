import { commandErrorMessage } from "../../commandErrors";
/**
 * The words for a short-code failure (plan slice FF1), or null for any other
 * code; People's and Spaces' error messages ask this first.
 */
export function shortCodeErrorMessage(code: string): string | null {
  return code.startsWith("code_") || ["own_friend_code", "space_codes_full", "member_friend_code_unavailable",
    "member_unreachable", "member_invite_timeout", "member_friend_requests_refused", "member_invite_busy",
    "short_code_failed"].includes(code)
    ? commandErrorMessage("fr", code, "shortCodes.shortCodeErrorMessage") : null;
}

export const shortCodesMessages = {
  scanQr: "Scanner un QR",
  scanFriendTitle: "Scanner le QR d'un ami",
  scanSpaceTitle: "Scanner le QR d'un Space",
  scanPairTitle: "Scanner le code du nouvel appareil",
  scanJoinTitle: "Scanner le code sur ton autre appareil",
  scanHint: "Pointe la caméra vers le code. Vérifie le champ avant de confirmer.",
  scanPermissionDenied: "L'accès à la caméra est nécessaire pour scanner. Autorise-le dans les réglages de l'appli Android, ou colle le code.",
  iosScanPermissionDenied: "L'accès à la caméra est nécessaire pour scanner. Autorise-le dans les réglages iOS, ou colle le code.",
  scanTimeout: "Le scanner s'est fermé après cinq minutes. Tu peux le rouvrir.",
  scanUnavailable: "La caméra n'a pas pu scanner. Réessaie ou colle le code.",
  scanUnsupported: "Ce QR ne va pas ici. Scanne le bon type de code.",
  friendCodeTitle: "Ton code d'ami",
  friendCodeDetail: "Toute personne avec ce code peut t'envoyer une demande d'ami. Il change chaque jour.",
  friendCodePreparing: "Préparation de ton code d'ami…",
  friendCodeRetry: "Réessaie",
  codeStepPreparing: "Préparation de ton code…",
  codeStepPublishing: "Publication de ton code…",
  codeSlow: "Ça prend plus de temps que d'habitude. Vérifie ta connexion.",
  connecting: "Connexion au réseau…",
  friendCodeQrTitle: "QR du code d'ami",
  friendCodeQrDetail: "Ce QR n'expire pas. Ne le partage qu'avec les personnes dont tu veux des nouvelles.",
  friendLinkLabel: "Lien d'ami",
  fullInviteShow: "Lien complet",
  fullInviteHide: "Masquer le lien complet",
  fullInviteDetail: "Fonctionne même quand le code ne peut pas être retrouvé.",
  changeLink: "Changer le lien",
  changeLinkTitle: "Changer ton lien d'ami ?",
  changeLinkDetail:
    "L'ancien lien et le QR cesseront bientôt de fonctionner. Tes amis restent.",
  copyCode: "Copier le code",
  copyLink: "Copier le lien",
  copied: "Copié",
  copyFailed: "Impossible de copier dans le presse-papiers.",
  showQr: "Afficher le QR",
  codeQr: (code: string) => `QR pour ${code}`,
  changeCode: "Changer le code",
  changeCodeTitle: "Changer ton code d'ami ?",
  changeCodeDetail:
    "L'ancien code cessera bientôt de fonctionner. Tes amis restent.",
  changeCodeConfirm: "Changer le code",
  friendFieldLabel: "Code d'ami ou invitation",
  friendFieldHint: "Un code d'ami ressemble à 4XH2K-9MQ7R ou commence par YAPPERS:. Une longue invitation fonctionne aussi.",
  findPerson: "Trouver",
  previewQuestion: "C'est bien la personne que tu attends ?",
  messageFriend: "Envoyer un message",
  previewUnnamed: "Aucun nom partagé",
  friendFieldRequired: "Saisis un code d'ami ou colle une invitation.",
  wrongKindInFriendField: "C'est un code de Space. Utilise-le dans Rejoindre avec un code ou un lien.",
  spaceFieldLabel: "Code ou lien d'invitation",
  spaceFieldHint: "Colle un code court comme 4XH2K-9MQ7R, un code commençant par YAPPERS: ou un lien d'adhésion.",
  wrongKindInSpaceField: "C'est un code d'ami. Utilise-le dans Ajouter une personne.",
  memberRequestSent: (name: string) => `Demande d'ami envoyée à ${name}.`,
  memberRequestFailed: (name: string) => `Impossible d'envoyer une demande d'ami à ${name}`,
  dismiss: "Ignorer",
} as const;
