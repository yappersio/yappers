import type { MessageCatalog } from "../../types";

import { platformVaultErrorMessage } from "./feedback";

export const profileMessages: MessageCatalog["profile"] = {
  editProfile: "Profilini düzenle",
  displayName: "Görünen ad",
  about: "Hakkında",
  status: "Durum",
  saveFailed: (code: string) =>
    platformVaultErrorMessage(code) ?? "Profil kaydedilemedi.",
  invalid: "Profil bilgileri geçersiz.",
};
