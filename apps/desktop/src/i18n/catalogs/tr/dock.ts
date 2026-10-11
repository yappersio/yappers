import type { DeviceSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const dockMessages: MessageCatalog["dock"] = {
  devices: "Kişiler ve cihazlar",
  localDevice: "Bu cihaz",
  deviceState: (state: DeviceSnapshot["status"]): string => {
    switch (state) {
      case "active":
        return "Etkin";
      case "pending":
        return "Eşleştirme tamamlanmadı";
      case "revoked":
        return "İptal edildi";
      case "conflict":
        return "Çakışma";
      case "inactive":
        return "Pasif";
    }
  },
  newGroup: "Yeni grup",
  renameGroupTitle: "Grubu yeniden adlandır",
  groupName: "Grup adı",
  groupNameInvalid: "Bir grup adı gir.",
  groupRenameFailed: "Grup adı bu cihaza kaydedilemedi.",
  saveGroupName: "Grup adını kaydet",
  folderArt: "Klasör simgesini veya fotoğrafını değiştir",
  folderArtTitle: (name: string): string => `Klasör görseli: ${name}`,
  folderArtLocal: "Bu cihazda kaydedilir.",
  folderUseIcon: "Simgeyi kullan",
  folderChoosePhoto: "Fotoğraf seç",
  folderUsePhoto: "Fotoğrafı kullan",
  folderArtFailed: "Klasör görseli bu cihazda kaydedilemedi.",
  folderResetArt: "Klasör görselini sıfırla",
  folderResetArtDetail: "Bu klasörün özel simgesi veya fotoğrafı bu cihazdan kaldırılsın mı?",
};
