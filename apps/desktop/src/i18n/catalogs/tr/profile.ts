import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";



export const profileMessages: MessageCatalog["profile"] = {
  editProfile: "Profilini düzenle",
  displayName: "Görünen ad",
  about: "Hakkında",
  status: "Durum",
  statusHint: "Adının yanında görünür; çevrimiçi olduğunu göstermez.",
  saveFailed: (code: string) =>
    commandErrorMessage("tr", code, "profile.saveFailed"),
  invalid: "Profil bilgileri geçersiz.",
};
