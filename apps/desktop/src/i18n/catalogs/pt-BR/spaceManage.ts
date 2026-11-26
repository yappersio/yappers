import { commandErrorMessage } from "../../commandErrors";
// Catalog of managing a Space and its channels from the interface (test round 1, T29a to T29c and T40):
// the Space's name and its deletion, what the members and the owner's other devices are told of it, a
// channel's edit and deletion, where a channel or a category is created from, the topic in the channel
// header and the unread circle. The Spaces words the rest of the surface shares stay in `scopedSpaces`.



export const spaceManageMessages = {
  // Space settings: the name (`manage_space`).
  spaceNameSave: "Salvar nome",
  spaceNameSaved: "Nome salvo.",

  // Space settings: deleting the Space (the owner only).
  deleteSpaceHeading: "Excluir este Space",
  deleteSpaceHint: "Ele some para todos os membros. Isso não pode ser desfeito.",
  deleteSpaceButton: "Excluir Space",
  deleteSpaceTitle: (name: string) => `Excluir ${name}?`,
  deleteSpaceDetail:
    "Ele some para todos os membros. Isso não pode ser desfeito.",
  deleteSpaceTypePrompt: (name: string) => `Digite ${name} para excluir.`,
  deleteSpaceConfirm: "Excluir Space",
  deleteSpaceStale: "Este Space foi excluído nesse meio-tempo.",

  // What the members, and the owner's other devices, are told.
  spaceDeletedTitle: "Space excluído",
  spaceDeletedNotice: (name: string) => `${name} foi excluído.`,
  spaceDeletedByOwnerNotice: (name: string) => `${name} foi excluído pelo proprietário.`,

  // A channel's actions menu and its edit form.
  editChannel: "Editar canal…",
  editChannelTitle: (name: string) => `Editar #${name}`,
  channelTopicLabel: "Tópico",
  channelAppChatLabel: "Chat ao lado do Yapp",
  channelAppChatHint: "As mensagens deste canal de texto aparecem ao lado do Yapp. Desligado: só o Yapp.",
  channelCallChatLabel: "Chat da chamada",
  channelCallChatHint: "O canal de texto mostrado ao lado desta chamada.",
  channelChatOff: "Desligado",
  channelTopicHint: "Aparece no cabeçalho do canal. Opcional.",
  channelTopicTooLong: "Esse tópico é longo demais.",
  channelEditGone: (name: string) => `#${name} foi excluído enquanto você o editava.`,

  // Deleting a channel.
  deleteChannel: "Excluir canal…",
  deleteChannelTitle: (name: string) => `Excluir #${name}?`,
  deleteChannelDetail:
    "Ele some para todos os membros, com as mensagens. Isso não pode ser desfeito.",
  deleteChannelVoiceDetail:
    "Ele some para todos e a chamada termina. Isso não pode ser desfeito.",
  deleteChannelConnected: "Você está na chamada dele, então excluí-lo vai desconectar você.",
  deleteChannelConnectedSharing:
    "Excluí-lo desconecta você e encerra sua transmissão.",
  deleteChannelConfirm: "Excluir canal",
  deleteChannelStale: "Este canal foi excluído nesse meio-tempo.",

  // Where a channel or a category is created from.
  createChannelIn: (category: string) => `Criar um canal em ${category}`,
  createCategoryTitle: "Criar uma categoria",
  channelListActions: "Ações da lista de canais",

  // A category header's actions menu (right click, long press): rename, create here, delete.
  categoryActions: (name: string) => `Ações de ${name}`,
  renameCategory: "Renomear categoria…",
  createChannelHere: "Criar canal aqui",
  deleteCategory: "Excluir categoria…",
  collapseCategory: "Recolher",
  expandCategory: "Expandir",
  categoryPermissions: "Permissões…",
  deleteCategoryTitle: (name: string) => `Excluir a categoria ${name}?`,
  deleteCategoryDetail: "Os canais dela continuam e ficam sem categoria.",
  deleteCategoryConfirm: "Excluir categoria",

  // The channel header's topic.
  channelTopicShow: "Mostrar o tópico completo",
  channelTopicPanelTitle: (channelName: string) => `Tópico de #${channelName}`,

  // The unread circle of a folded category.
  unreadInCategory: (display: string) => `${display} não lidas nesta categoria`,

  errorMessage: (code: string | null): string => commandErrorMessage("pt-BR", code, "spaceManage.errorMessage"),
} as const;
