import type { DeviceSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const dockMessages: MessageCatalog["dock"] = {
  devices: "Kişiler ve cihazlar",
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
  newGroup: "Yeni grup",
  renameGroupTitle: "Grubu yeniden adlandır",
  groupName: "Grup adı",
  groupNameInvalid: "Bir grup adı gir.",
  groupRenameFailed: "Grup adı bu cihaza kaydedilemedi.",
  saveGroupName: "Grup adını kaydet",
};
