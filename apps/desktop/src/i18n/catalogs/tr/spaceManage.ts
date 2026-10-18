import { commandErrorMessage } from "../../commandErrors";
// Turkish catalog mirror of ../en/spaceManage.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";



export const spaceManageMessages: MessageCatalog["spaceManage"] = {
  spaceNameSave: "Adı kaydet",
  spaceNameSaved: "Ad kaydedildi.",

  deleteSpaceHeading: "Bu Space'i sil",
  deleteSpaceHint: "Tüm üyeler için silinir. Geri alınamaz.",
  deleteSpaceButton: "Space'i sil",
  deleteSpaceTitle: (name: string) => `${name} silinsin mi?`,
  deleteSpaceDetail:
    "Space tüm üyeler için silinir; geri alınamaz. Bunu yalnızca sahibi yapabilir.",
  deleteSpaceTypePrompt: (name: string) => `Silmek için ${name} yaz.`,
  deleteSpaceConfirm: "Space'i sil",
  deleteSpaceStale: "Bu Space bu arada silindi.",

  spaceDeletedTitle: "Space silindi",
  spaceDeletedNotice: (name: string) => `${name} silindi.`,
  spaceDeletedByOwnerNotice: (name: string) => `${name} sahibi tarafından silindi.`,

  editChannel: "Kanalı düzenle…",
  editChannelTitle: (name: string) => `#${name} kanalını düzenle`,
  channelTopicLabel: "Konu",
  channelTopicHint: "Kanal başlığında görünür.",
  channelTopicTooLong: "Bu konu çok uzun.",
  channelEditGone: (name: string) => `#${name} sen düzenlerken silindi.`,

  deleteChannel: "Kanalı sil…",
  deleteChannelTitle: (name: string) => `#${name} silinsin mi?`,
  deleteChannelDetail:
    "Mesajlarıyla birlikte tüm üyeler için silinir. Geri alınamaz.",
  deleteChannelVoiceDetail:
    "Tüm üyeler için silinir ve sesteki herkes çıkarılır. Geri alınamaz.",
  deleteChannelConnected: "Bu kanalın sesindesin; silersen çıkarsın.",
  deleteChannelConnectedSharing:
    "Bu kanalın sesindesin ve ekranını paylaşıyorsun; silersen çıkarsın ve yayının durur.",
  deleteChannelConfirm: "Kanalı sil",
  deleteChannelStale: "Bu kanal bu arada silindi.",

  createChannelIn: (category: string) => `${category} kategorisinde kanal oluştur`,
  createCategoryTitle: "Bir kategori oluştur",
  channelListActions: "Kanal listesi işlemleri",

  channelTopicShow: "Konunun tamamını göster",
  channelTopicPanelTitle: (channelName: string) => `#${channelName} konusu`,

  unreadInCategory: (display: string) => `Bu kategoride ${display} okunmamış`,

  errorMessage: (code: string | null): string => commandErrorMessage("tr", code, "spaceManage.errorMessage"),
};
