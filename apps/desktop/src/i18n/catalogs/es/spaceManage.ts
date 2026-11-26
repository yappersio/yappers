import { commandErrorMessage } from "../../commandErrors";
// Catalog of managing a Space and its channels from the interface (test round 1, T29a to T29c and T40):
// the Space's name and its deletion, what the members and the owner's other devices are told of it, a
// channel's edit and deletion, where a channel or a category is created from, the topic in the channel
// header and the unread circle. The Spaces words the rest of the surface shares stay in `scopedSpaces`.



export const spaceManageMessages = {
  // Space settings: the name (`manage_space`).
  spaceNameSave: "Guardar nombre",
  spaceNameSaved: "Nombre guardado.",

  // Space settings: deleting the Space (the owner only).
  deleteSpaceHeading: "Eliminar este Space",
  deleteSpaceHint: "Desaparece para todos los miembros. No se puede deshacer.",
  deleteSpaceButton: "Eliminar Space",
  deleteSpaceTitle: (name: string) => `¿Eliminar ${name}?`,
  deleteSpaceDetail:
    "Desaparece para todos los miembros. No se puede deshacer.",
  deleteSpaceTypePrompt: (name: string) => `Escribe ${name} para eliminarlo.`,
  deleteSpaceConfirm: "Eliminar Space",
  deleteSpaceStale: "Este Space se eliminó mientras tanto.",

  // What the members, and the owner's other devices, are told.
  spaceDeletedTitle: "Space eliminado",
  spaceDeletedNotice: (name: string) => `${name} se eliminó.`,
  spaceDeletedByOwnerNotice: (name: string) => `${name} fue eliminado por su propietario.`,

  // A channel's actions menu and its edit form.
  editChannel: "Editar canal…",
  editChannelTitle: (name: string) => `Editar #${name}`,
  channelTopicLabel: "Tema",
  channelAppChatLabel: "Chat junto a la Yapp",
  channelAppChatHint: "Los mensajes de este canal de texto aparecen junto a la Yapp. Desactivado: solo la Yapp.",
  channelCallChatLabel: "Chat de la llamada",
  channelCallChatHint: "El canal de texto que aparece junto a esta llamada.",
  channelChatOff: "Desactivado",
  channelTopicHint: "Se muestra en la cabecera del canal. Opcional.",
  channelTopicTooLong: "Ese tema es demasiado largo.",
  channelEditGone: (name: string) => `#${name} se eliminó mientras lo editabas.`,

  // Deleting a channel.
  deleteChannel: "Eliminar canal…",
  deleteChannelTitle: (name: string) => `¿Eliminar #${name}?`,
  deleteChannelDetail:
    "Desaparece para todos los miembros, con sus mensajes. No se puede deshacer.",
  deleteChannelVoiceDetail:
    "Desaparece para todos y su llamada termina. No se puede deshacer.",
  deleteChannelConnected: "Estás en su llamada, así que eliminarlo te desconecta.",
  deleteChannelConnectedSharing:
    "Eliminarlo te desconecta y detiene tu transmisión.",
  deleteChannelConfirm: "Eliminar canal",
  deleteChannelStale: "Este canal se eliminó mientras tanto.",

  // Where a channel or a category is created from.
  createChannelIn: (category: string) => `Crear un canal en ${category}`,
  createCategoryTitle: "Crear una categoría",
  channelListActions: "Acciones de la lista de canales",

  // A category header's actions menu (right click, long press): rename, create here, delete.
  categoryActions: (name: string) => `Acciones para ${name}`,
  renameCategory: "Cambiar nombre de categoría…",
  createChannelHere: "Crear canal aquí",
  deleteCategory: "Eliminar categoría…",
  collapseCategory: "Contraer",
  expandCategory: "Expandir",
  categoryPermissions: "Permisos…",
  deleteCategoryTitle: (name: string) => `¿Eliminar la categoría ${name}?`,
  deleteCategoryDetail: "Sus canales se quedan y pasan a no tener categoría.",
  deleteCategoryConfirm: "Eliminar categoría",

  // The channel header's topic.
  channelTopicShow: "Mostrar el tema completo",
  channelTopicPanelTitle: (channelName: string) => `Tema de #${channelName}`,

  // The unread circle of a folded category.
  unreadInCategory: (display: string) => `${display} sin leer en esta categoría`,

  errorMessage: (code: string | null): string => commandErrorMessage("en", code, "spaceManage.errorMessage"),
} as const;
