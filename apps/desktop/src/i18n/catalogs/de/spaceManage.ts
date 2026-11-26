import { commandErrorMessage } from "../../commandErrors";
// Catalog of managing a Space and its channels from the interface (test round 1, T29a to T29c and T40):
// the Space's name and its deletion, what the members and the owner's other devices are told of it, a
// channel's edit and deletion, where a channel or a category is created from, the topic in the channel
// header and the unread circle. The Spaces words the rest of the surface shares stay in `scopedSpaces`.



export const spaceManageMessages = {
  // Space settings: the name (`manage_space`).
  spaceNameSave: "Namen speichern",
  spaceNameSaved: "Name gespeichert.",

  // Space settings: deleting the Space (the owner only).
  deleteSpaceHeading: "Diesen Space löschen",
  deleteSpaceHint: "Er verschwindet für alle Mitglieder. Das kann nicht rückgängig gemacht werden.",
  deleteSpaceButton: "Space löschen",
  deleteSpaceTitle: (name: string) => `${name} löschen?`,
  deleteSpaceDetail:
    "Er verschwindet für alle Mitglieder. Das kann nicht rückgängig gemacht werden.",
  deleteSpaceTypePrompt: (name: string) => `Gib ${name} ein, um ihn zu löschen.`,
  deleteSpaceConfirm: "Space löschen",
  deleteSpaceStale: "Dieser Space wurde inzwischen gelöscht.",

  // What the members, and the owner's other devices, are told.
  spaceDeletedTitle: "Space gelöscht",
  spaceDeletedNotice: (name: string) => `${name} wurde gelöscht.`,
  spaceDeletedByOwnerNotice: (name: string) => `${name} wurde vom Eigentümer gelöscht.`,

  // A channel's actions menu and its edit form.
  editChannel: "Kanal bearbeiten…",
  editChannelTitle: (name: string) => `#${name} bearbeiten`,
  channelTopicLabel: "Thema",
  channelAppChatLabel: "Chat neben der Yapp",
  channelAppChatHint: "Die Nachrichten dieses Textkanals stehen neben der Yapp. Aus: nur die Yapp.",
  channelCallChatLabel: "Anruf-Chat",
  channelCallChatHint: "Der Textkanal neben diesem Anruf.",
  channelChatOff: "Aus",
  channelTopicHint: "Wird in der Kopfzeile des Kanals angezeigt. Optional.",
  channelTopicTooLong: "Dieses Thema ist zu lang.",
  channelEditGone: (name: string) => `#${name} wurde gelöscht, während du ihn bearbeitet hast.`,

  // Deleting a channel.
  deleteChannel: "Kanal löschen…",
  deleteChannelTitle: (name: string) => `#${name} löschen?`,
  deleteChannelDetail:
    "Er verschwindet mit seinen Nachrichten für alle Mitglieder. Das kann nicht rückgängig gemacht werden.",
  deleteChannelVoiceDetail:
    "Er verschwindet für alle und sein Anruf endet. Das kann nicht rückgängig gemacht werden.",
  deleteChannelConnected: "Du bist in seinem Anruf; beim Löschen wirst du getrennt.",
  deleteChannelConnectedSharing:
    "Beim Löschen wirst du getrennt und dein Stream endet.",
  deleteChannelConfirm: "Kanal löschen",
  deleteChannelStale: "Dieser Kanal wurde inzwischen gelöscht.",

  // Where a channel or a category is created from.
  createChannelIn: (category: string) => `Kanal in ${category} erstellen`,
  createCategoryTitle: "Kategorie erstellen",
  channelListActions: "Aktionen der Kanalliste",

  // A category header's actions menu (right click, long press): rename, create here, delete.
  categoryActions: (name: string) => `Aktionen für ${name}`,
  renameCategory: "Kategorie umbenennen…",
  createChannelHere: "Kanal hier erstellen",
  deleteCategory: "Kategorie löschen…",
  collapseCategory: "Einklappen",
  expandCategory: "Ausklappen",
  categoryPermissions: "Berechtigungen…",
  deleteCategoryTitle: (name: string) => `Kategorie ${name} löschen?`,
  deleteCategoryDetail: "Die Kanäle darin bleiben und gehören danach zu keiner Kategorie.",
  deleteCategoryConfirm: "Kategorie löschen",

  // The channel header's topic.
  channelTopicShow: "Ganzes Thema anzeigen",
  channelTopicPanelTitle: (channelName: string) => `Thema von #${channelName}`,

  // The unread circle of a folded category.
  unreadInCategory: (display: string) => `${display} ungelesen in dieser Kategorie`,

  errorMessage: (code: string | null): string => commandErrorMessage("de", code, "spaceManage.errorMessage"),
} as const;
