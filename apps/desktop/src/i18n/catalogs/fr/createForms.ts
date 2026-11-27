// The Create Space and Create channel forms (test round 1, T15 and F): what
// they add to the shared Spaces words in `scopedSpaces` -- the admission
// cards, the Space icon, the category and the private switch, and what they
// say when a step after the creation fails. Titles, name fields and the error
// sentences stay in `scopedSpaces`.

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
} as const;
