import type { DeviceSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const dockMessages: MessageCatalog["dock"] = {
  navigation: "Hub Dock",
  collapse: "Dock'u daralt",
  expand: "Dock'u genişlet",
  home: "Ana Sayfa",
  people: "Kişiler",
  messages: "Mesajlar",
  spaces: "Space'ler",
  devicesDestination: "Cihazlar",
  settings: "Ayarlar",
  activity: "Ağ etkinliği",
  openActivityFromDock: "Dock'tan Ağ etkinliğini aç",
  devices: "Kişiler ve cihazlar",
  contact: (name: string) => `Dock'tan ${name} kişisine mesaj gönder`,
  acceptedContact: "Kabul edilmiş kişi",
  localDevice: "Bu cihaz",
  device: (generation: number, id: string) => `${generation}. nesil cihaz, ${id}`,
  deviceState: (state: DeviceSnapshot["status"]): string => {
    switch (state) {
      case "active":
        return "Etkin";
      case "revoked":
        return "İptal edildi";
      case "conflict":
        return "Çakışma";
      case "inactive":
        return "Pasif";
    }
  },
  manage: (label: string) => `Yönet: ${label}`,
  pin: "Sabitle",
  unpin: "Sabitlemeyi kaldır",
  moveUp: "Yukarı taşı",
  moveDown: "Aşağı taşı",
  moveToNewGroup: "Yeni gruba taşı",
  moveToGroup: (label: string) => `${label} grubuna taşı`,
  removeFromGroup: "Gruptan çıkar",
  newGroup: "Yeni grup",
  group: (label: string) => `${label} grubu`,
  folderActions: (label: string) => `${label} için eylemler`,
  renameGroup: (label: string) => `${label} adını değiştir`,
  renameGroupTitle: "Grubu yeniden adlandır",
  groupName: "Grup adı",
  groupNameInvalid: "Bir grup adı gir.",
  groupRenameFailed: "Grup adı bu cihaza kaydedilemedi.",
  saveGroupName: "Grup adını kaydet",
  cancelGroupRename: "Grup yeniden adlandırmayı iptal et",
  more: "Diğer Dock öğeleri",
  layoutLoading: "Dock yerleşimi yükleniyor",
  layoutError: "Yerel yerleşim kaydedilemedi.",
  retryLayout: "Yerel yerleşimi kaydetmeyi tekrar dene",
};
