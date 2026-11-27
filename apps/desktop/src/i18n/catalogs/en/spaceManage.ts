import { commandErrorMessage } from "../../commandErrors";
// Catalog of managing a Space and its channels from the interface (test round 1, T29a to T29c and T40):
// the Space's name and its deletion, what the members and the owner's other devices are told of it, a
// channel's edit and deletion, where a channel or a category is created from, the topic in the channel
// header and the unread circle. The Spaces words the rest of the surface shares stay in `scopedSpaces`.



export const spaceManageMessages = {
  // Space settings: the name (`manage_space`).
  spaceNameSave: "Save name",
  spaceNameSaved: "Name saved.",

  // Space settings: deleting the Space (the owner only).
  deleteSpaceHeading: "Delete this Space",
  deleteSpaceHint: "It disappears for every member. This cannot be undone.",
  deleteSpaceButton: "Delete Space",
  deleteSpaceTitle: (name: string) => `Delete ${name}?`,
  deleteSpaceDetail:
    "It disappears for every member. This can't be undone.",
  deleteSpaceTypePrompt: (name: string) => `Type ${name} to delete it.`,
  deleteSpaceConfirm: "Delete Space",
  deleteSpaceStale: "This Space was deleted meanwhile.",

  // What the members, and the owner's other devices, are told.
  spaceDeletedTitle: "Space deleted",
  spaceDeletedNotice: (name: string) => `${name} was deleted.`,
  spaceDeletedByOwnerNotice: (name: string) => `${name} was deleted by its owner.`,

  // A channel's actions menu and its edit form.
  editChannel: "Edit channel…",
  editChannelTitle: (name: string) => `Edit #${name}`,
  channelTopicLabel: "Topic",
  channelAppChatLabel: "Chat beside the Yapp",
  channelAppChatHint: "People see this text channel's messages beside the Yapp. Off: only the Yapp.",
  channelCallChatLabel: "Call chat",
  channelCallChatHint: "The text channel shown beside this call.",
  channelChatOff: "Off",
  channelTopicHint: "Shown in the channel's header. Optional.",
  channelTopicTooLong: "That topic is too long.",
  channelEditGone: (name: string) => `#${name} was deleted while you were editing it.`,

  // Deleting a channel.
  deleteChannel: "Delete channel…",
  deleteChannelTitle: (name: string) => `Delete #${name}?`,
  deleteChannelDetail:
    "It disappears for every member, with its messages. This can't be undone.",
  deleteChannelVoiceDetail:
    "It disappears for everyone and its call ends. This can't be undone.",
  deleteChannelConnected: "You are in its call, so deleting it disconnects you.",
  deleteChannelConnectedSharing:
    "Deleting it disconnects you and stops your stream.",
  deleteChannelConfirm: "Delete channel",
  deleteChannelStale: "This channel was deleted meanwhile.",

  // Where a channel or a category is created from.
  createChannelIn: (category: string) => `Create a channel in ${category}`,
  createCategoryTitle: "Create a category",
  channelListActions: "Channel list actions",

  // A category header's actions menu (right click, long press): rename, create here, delete.
  categoryActions: (name: string) => `Actions for ${name}`,
  renameCategory: "Rename category…",
  createChannelHere: "Create channel here",
  deleteCategory: "Delete category…",
  collapseCategory: "Collapse",
  expandCategory: "Expand",
  categoryPermissions: "Permissions…",
  deleteCategoryTitle: (name: string) => `Delete category ${name}?`,
  deleteCategoryDetail: "Its channels stay and move to no category.",
  deleteCategoryConfirm: "Delete category",

  // The channel header's topic.
  channelTopicShow: "Show the full topic",
  channelTopicPanelTitle: (channelName: string) => `Topic of #${channelName}`,

  // The unread circle of a folded category.
  unreadInCategory: (display: string) => `${display} unread in this category`,

  errorMessage: (code: string | null): string => commandErrorMessage("en", code, "spaceManage.errorMessage"),
} as const;
