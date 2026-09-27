import type { MessageCatalog } from "../../types";

import { platformVaultErrorMessage } from "./feedback";

export const profileMessages: MessageCatalog["profile"] = {
  editProfile: "Profilini düzenle",
  displayName: "Görünen ad",
  about: "Hakkında",
  status: "Durum",
  statusHint: "Adının yanında gösterilir; asla çevrimiçi durumu değildir.",
  saveFailed: (code: string) =>
    platformVaultErrorMessage(code) ?? "Profil kaydedilemedi.",
  invalid: "Profil bilgileri geçersiz.",
};
