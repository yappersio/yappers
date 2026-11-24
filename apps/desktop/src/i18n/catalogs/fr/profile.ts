import { commandErrorMessage } from "../../commandErrors";
export const profileMessages = {
  editProfile: "Modifier le profil",
  displayName: "Nom affiché",
  about: "À propos",
  status: "Statut",
  statusHint: "Affiché à côté de ton nom ; ce n'est pas ton statut en ligne.",
  saveFailed: (code: string) =>
    commandErrorMessage("fr", code, "profile.saveFailed"),
  invalid: "Les informations du profil sont invalides.",
} as const;
