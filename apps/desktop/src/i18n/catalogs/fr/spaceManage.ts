import { commandErrorMessage } from "../../commandErrors";
// Catalog of managing a Space and its channels from the interface (test round 1, T29a to T29c and T40):
// the Space's name and its deletion, what the members and the owner's other devices are told of it, a
// channel's edit and deletion, where a channel or a category is created from, the topic in the channel
// header and the unread circle. The Spaces words the rest of the surface shares stay in `scopedSpaces`.



export const spaceManageMessages = {
  // Space settings: the name (`manage_space`).
  spaceNameSave: "Enregistrer le nom",
  spaceNameSaved: "Nom enregistré.",

  // Space settings: deleting the Space (the owner only).
  deleteSpaceHeading: "Supprimer ce Space",
  deleteSpaceHint: "Il disparaît pour tous les membres. C'est irréversible.",
  deleteSpaceButton: "Supprimer le Space",
  deleteSpaceTitle: (name: string) => `Supprimer ${name} ?`,
  deleteSpaceDetail:
    "Il disparaît pour tous les membres. C'est irréversible.",
  deleteSpaceTypePrompt: (name: string) => `Tape ${name} pour le supprimer.`,
  deleteSpaceConfirm: "Supprimer le Space",
  deleteSpaceStale: "Ce Space a été supprimé entre-temps.",

  // What the members, and the owner's other devices, are told.
  spaceDeletedTitle: "Space supprimé",
  spaceDeletedNotice: (name: string) => `${name} a été supprimé.`,
  spaceDeletedByOwnerNotice: (name: string) => `${name} a été supprimé par son propriétaire.`,

  // A channel's actions menu and its edit form.
  editChannel: "Modifier le salon…",
  editChannelTitle: (name: string) => `Modifier #${name}`,
  channelTopicLabel: "Sujet",
  channelAppChatLabel: "Discussion à côté de la Yapp",
  channelAppChatHint: "Les messages de ce salon textuel s'affichent à côté de la Yapp. Désactivée : la Yapp seule.",
  channelCallChatLabel: "Discussion de l'appel",
  channelCallChatHint: "Le salon textuel affiché à côté de cet appel.",
  channelChatOff: "Désactivée",
  channelTopicHint: "Affiché dans l'en-tête du salon. Facultatif.",
  channelTopicTooLong: "Ce sujet est trop long.",
  channelEditGone: (name: string) => `#${name} a été supprimé pendant que tu le modifiais.`,

  // Deleting a channel.
  deleteChannel: "Supprimer le salon…",
  deleteChannelTitle: (name: string) => `Supprimer #${name} ?`,
  deleteChannelDetail:
    "Il disparaît pour tous les membres, avec ses messages. C'est irréversible.",
  deleteChannelVoiceDetail:
    "Il disparaît pour tout le monde et son appel se termine. C'est irréversible.",
  deleteChannelConnected: "Tu es dans son appel, le supprimer te déconnectera.",
  deleteChannelConnectedSharing:
    "Le supprimer te déconnecte et arrête ton partage.",
  deleteChannelConfirm: "Supprimer le salon",
  deleteChannelStale: "Ce salon a été supprimé entre-temps.",

  // Where a channel or a category is created from.
  createChannelIn: (category: string) => `Créer un salon dans ${category}`,
  createCategoryTitle: "Créer une catégorie",
  channelListActions: "Actions de la liste des salons",

  // A category header's actions menu (right click, long press): rename, create here, delete.
  categoryActions: (name: string) => `Actions pour ${name}`,
  renameCategory: "Renommer la catégorie…",
  createChannelHere: "Créer un salon ici",
  deleteCategory: "Supprimer la catégorie…",
  collapseCategory: "Replier",
  expandCategory: "Déplier",
  categoryPermissions: "Permissions…",
  deleteCategoryTitle: (name: string) => `Supprimer la catégorie ${name} ?`,
  deleteCategoryDetail: "Ses salons restent et se retrouvent sans catégorie.",
  deleteCategoryConfirm: "Supprimer la catégorie",

  // The channel header's topic.
  channelTopicShow: "Afficher le sujet complet",
  channelTopicPanelTitle: (channelName: string) => `Sujet de #${channelName}`,

  // The unread circle of a folded category.
  unreadInCategory: (display: string) => {
    const plural = new Intl.PluralRules("fr-FR").select(Number(display.replace(/\s/g, "")));
    return `${display} ${plural === "one" ? "non lu" : "non lus"} dans cette catégorie`;
  },

  errorMessage: (code: string | null): string => commandErrorMessage("fr", code, "spaceManage.errorMessage"),
} as const;
