// Turkish catalog mirror of ../en/spaceManage.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

import { scopedSpacesMessages } from "./scopedSpaces";

export const spaceManageMessages: MessageCatalog["spaceManage"] = {
  spaceNameSave: "Adı kaydet",
  spaceNameSaved: "Ad kaydedildi.",

  deleteSpaceHeading: "Bu Space'i sil",
  deleteSpaceHint: "Tüm üyeler için ortadan kalkar. Bu geri alınamaz.",
  deleteSpaceButton: "Space'i sil",
  deleteSpaceTitle: (name: string) => `${name} silinsin mi?`,
  deleteSpaceDetail:
    "Space tüm üyeler için ortadan kalkar ve bu geri alınamaz. Bunu yalnızca sahibi olarak sen yapabilirsin.",
  deleteSpaceTypePrompt: (name: string) => `Silmek için ${name} yaz.`,
  deleteSpaceConfirm: "Space'i sil",
  deleteSpaceStale: "Bu Space bu arada silindi.",

  spaceDeletedTitle: "Space silindi",
  spaceDeletedNotice: (name: string) => `${name} silindi.`,
  spaceDeletedByOwnerNotice: (name: string) => `${name} sahibi tarafından silindi.`,

  editChannel: "Kanalı düzenle…",
  editChannelTitle: (name: string) => `#${name} kanalını düzenle`,
  channelTopicLabel: "Konu",
  channelTopicHint: "Kanalın başlığında görünür. İsteğe bağlı.",
  channelTopicTooLong: "Bu konu çok uzun.",
  channelEditGone: (name: string) => `#${name} sen düzenlerken silindi.`,

  deleteChannel: "Kanalı sil…",
  deleteChannelTitle: (name: string) => `#${name} silinsin mi?`,
  deleteChannelDetail:
    "Tüm üyeler için, mesajlarıyla birlikte, cihazları silmeyi aldıkça ortadan kalkar. Bu geri alınamaz.",
  deleteChannelVoiceDetail:
    "Tüm üyeler için ortadan kalkar ve görüşmedeki herkesin bağlantısı kesilir. Bu geri alınamaz.",
  deleteChannelConnected: "Bu kanalın görüşmesindesin; silersen bağlantın kesilir.",
  deleteChannelConnectedSharing:
    "Bu kanalın görüşmesindesin ve ekranını paylaşıyorsun; silersen bağlantın kesilir ve yayının durur.",
  deleteChannelConfirm: "Kanalı sil",
  deleteChannelStale: "Bu kanal bu arada silindi.",

  createChannelIn: (category: string) => `${category} kategorisinde kanal oluştur`,
  createCategoryTitle: "Bir kategori oluştur",
  channelListActions: "Kanal listesi işlemleri",

  channelTopicShow: "Konunun tamamını göster",
  channelTopicPanelTitle: (channelName: string) => `#${channelName} konusu`,

  unreadInCategory: (display: string) => `Bu kategoride ${display} okunmamış`,

  errorMessage: (code: string | null): string => {
    switch (code) {
      case "scoped_rejected":
        return "Bunu yapma iznin yok.";
      case "scoped_not_found":
        return "Bu zaten silinmiş.";
      default:
        return scopedSpacesMessages.errorMessage(code);
    }
  },
};
