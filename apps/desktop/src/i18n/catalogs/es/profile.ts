import { commandErrorMessage } from "../../commandErrors";
export const profileMessages = {
  editProfile: "Editar perfil",
  displayName: "Nombre visible",
  about: "Acerca de",
  status: "Estado",
  statusHint: "Se muestra junto a tu nombre; no es tu estado en línea.",
  saveFailed: (code: string) =>
    commandErrorMessage("en", code, "profile.saveFailed"),
  invalid: "Los datos del perfil no son válidos.",
} as const;
