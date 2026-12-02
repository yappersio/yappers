// The Create Space and Create channel forms (test round 1, T15 and F): what
// they add to the shared Spaces words in `scopedSpaces` -- the admission
// cards, the Space icon, the category and the private switch, and what they
// say when a step after the creation fails. Titles, name fields and the error
// sentences stay in `scopedSpaces`.

import type { DiscordMissingPart, DiscordSkipKind } from "../../../bridge/discordTemplateBridge";
import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const createFormsMessages = {
  nameTooLong: "Ce nom est trop long.",
  tryAgain: "Réessaie",
  skip: "Passer",

  // Create Space: who can join, chosen at creation.
  admissionLegend: "Qui peut rejoindre",
  admissionLabel: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Sur invitation";
      case "approval":
        return "Sur approbation";
      case "open":
        return "Ouvert";
    }
  },
  admissionDescription: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Seules les personnes invitées peuvent rejoindre.";
      case "approval":
        return "Les membres approuvent les demandes d'adhésion.";
      case "open":
        return "Toute personne avec le lien peut rejoindre.";
    }
  },
  admissionSaveFailed: (reason: string) =>
    `Ce choix n'a pas été enregistré. ${reason} Réessaie, ou change-le dans les réglages du Space.`,

  // Create Space: the optional icon.
  iconLabel: "Icône du Space",
  iconHint: "PNG ou JPEG, jusqu'à 512 Ko. Tout le monde dans le Space la voit.",
  iconChoose: "Choisir une image",
  iconChange: "Changer d'image",
  iconRemove: "Retirer l'image",
  iconSaveFailed: (reason: string) =>
    `L'icône n'a pas été enregistrée. ${reason} Réessaie, ou définis-la dans les réglages du Space.`,

  // A new Space's first channels, when they could not be made.
  defaultChannelsFailedTitle: "Les premiers salons manquent",
  defaultChannelsFailed: (reason: string) => `${reason} Ajoute des salons depuis la liste des salons.`,

  // Create channel: the category and the private switch.
  categoryLabel: "Catégorie",
  categoryNone: "Aucune catégorie",
  categoryNotSyncedNote: "Ce salon ne prendra pas les permissions de la catégorie tant qu'un gestionnaire ne les applique pas.",
  channelNotSyncedToast: "Le salon a été créé mais n'a pas pris les permissions de la catégorie ; un gestionnaire peut les appliquer.",
  categorySaveFailed: (reason: string) =>
    `Créé, mais pas déplacé dans cette catégorie. ${reason} Déplace-le depuis la liste.`,
  privateDescription:
    "Seuls les membres et les rôles que tu choisis peuvent lire et écrire. Le propriétaire et les admins le peuvent toujours.",

  // Create channel: the optional Channel settings section and the settings it saves after creation.
  channelSettingsTitle: "Réglages du salon",
  channelSettingsHint: "Facultatif. Tu peux les modifier plus tard.",
  optional: "Facultatif",
  topicSaveFailed: (reason: string) =>
    `Le salon a été créé, mais son sujet n'a pas été enregistré. ${reason} Définis-le dans les réglages du salon.`,
  slowModeSaveFailed: (reason: string) =>
    `Le salon a été créé, mais son mode lent n'a pas été enregistré. ${reason} Définis-le dans les réglages du salon.`,
  roomAppSetFailedTitle: "Le salon a été créé, mais sa Yapp n'a pas été définie",
  roomAppSetFailedLine: "Ouvre le salon et appuie sur Définir l'appli pour réessayer.",
  roomAppInstallerOnly:
    "Seules les personnes qui peuvent installer des applis peuvent choisir une Yapp ici. Tu peux créer le salon maintenant et définir sa Yapp plus tard.",
  roomAppPickFirst: "Choisis une Yapp pour créer ce salon.",

  // Create channel: the type cards, the announcement's writers and the channel icon.
  channelKindLabel: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Salon textuel";
      case "voice":
        return "Salon vocal";
      case "announcement":
        return "Salon d'annonces";
      case "app":
        return "Salle d'appli";
      case "forum":
        return "Forum";
    }
  },
  channelKindDescription: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Messages et fichiers";
      case "voice":
        return "Parle en direct";
      case "announcement":
        return "Tout le monde lit, des personnes choisies écrivent";
      case "app":
        return "Une Yapp pour tout le monde ici";
      case "forum":
        return "Des publications à discuter";
    }
  },
  writersLegend: "Qui peut écrire",
  writersDescription:
    "Tout le monde lit. Toi, le propriétaire et les admins pouvez toujours écrire ; ajoute d'autres personnes ci-dessous.",
  channelIconLabel: "Icône",
  channelIconNone: "Aucune icône",
  channelIconChoose: "Choisir une icône",
  channelIconChange: "Changer d'icône",
  channelIconRemove: "Retirer l'icône",
  channelIconMissing: "Cette icône a disparu. Choisis-en une autre ou retire-la.",
  channelIconSaving: "Enregistrement de l'icône…",
  channelIconSaveFailed: (reason: string) => `L'icône n'a pas été enregistrée. ${reason}`,

  // Import from a Discord template: its own dialog, opened from Create Space.
  discordImport: {
    entry: "Importer depuis un modèle Discord",
    title: "Importer depuis Discord",
    linkLabel: "Lien du modèle",
    linkHint: "Colle un lien discord.new ou discord.com/template. Seule la structure est reprise : salons, catégories et rôles.",
    linkInvalid: "Ce n'est pas un lien de modèle Discord.",
    preview: "Aperçu",
    back: "Retour",
    create: "Créer le Space",
    fetching: "Récupération du modèle sur Discord…",
    building: "Création de ton Space…",
    nameLabel: "Nom du Space",
    channelsHeading: "Salons",
    rolesHeading: "Rôles",
    skippedHeading: "Ne sera pas repris",
    noRoles: "Aucun rôle à part Tout le monde.",
    uncategorized: "Sans catégorie",
    private: "Privé",
    readOnly: "Lecture seule",
    privacyTitle: "Contacter Discord ?",
    privacyBody: "Pour lire le modèle, cet appareil le demande à discord.com, donc Discord voit ton adresse IP. Rien sur ton compte n'est envoyé.",
    privacyContinue: "Continuer",
    privacyCancel: "Annuler",
    doneTitle: "Ton Space est prêt",
    doneMissing: "Quelques éléments n'ont pas pu être créés. Tu peux les ajouter dans les réglages du Space.",
    openSpace: "Ouvrir le Space",
    skipReason: (kind: DiscordSkipKind): string => {
      switch (kind) {
        case "administrator_on_everyone":
          return "Administrateur sur @everyone n'est pas repris : chaque membre aurait toutes les permissions.";
        case "unmapped_permissions":
          return "Yappers n'a pas de permission équivalente.";
        case "member_overwrites":
          return "Les réglages pour des membres précis désignent des personnes du serveur Discord.";
        case "channel_permissions":
          return "Les salons Yappers ne gardent pas ces réglages de permissions.";
        case "role_restriction":
          return "Un rôle ne peut pas être masqué ni mis en lecture seule dans un salon que tous les autres utilisent.";
        case "slowmode":
          return "Le mode lent par salon n'est pas repris.";
        case "voice_user_limit":
          return "Ici, les salons vocaux n'ont pas de limite de personnes.";
        case "age_restricted":
          return "La restriction d'âge n'est pas reprise.";
        case "stage_as_voice":
          return "Les salons de conférence arrivent comme salons vocaux.";
        case "unsupported_channel":
          return "Yappers n'a pas de salon de ce type.";
        case "afk_channel":
          return "Yappers n'a pas de salon AFK.";
        case "verification_level":
          return "Le niveau de vérification n'est pas repris. Choisis qui peut rejoindre dans les réglages du Space.";
        case "explicit_content_filter":
          return "Le filtre de contenu n'est pas repris. Les réglages du Space ont un filtre de mots.";
        case "role_icon":
          return "Les icônes de rôle ne sont pas reprises.";
        case "server_language":
          return "La langue du serveur n'est pas reprise.";
      }
    },
    missingPart: (part: DiscordMissingPart): string => {
      switch (part) {
        case "everyone":
          return "Permissions de tout le monde";
        case "role":
          return "Rôle";
        case "category":
          return "Catégorie";
        case "category_permissions":
          return "Permissions de la catégorie";
        case "channel":
          return "Salon";
        case "channel_topic":
          return "Sujet du salon";
        case "channel_placement":
          return "Catégorie du salon";
        case "channel_permissions":
          return "Permissions du salon";
      }
    },
  },
} as const;
