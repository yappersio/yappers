import { commandErrorMessage } from "../../commandErrors";
export const profileMessages = {
  editProfile: "Profil bearbeiten",
  displayName: "Anzeigename",
  about: "Über mich",
  status: "Status",
  statusHint: "Wird neben deinem Namen angezeigt, nicht dein Online-Status.",
  saveFailed: (code: string) =>
    commandErrorMessage("de", code, "profile.saveFailed"),
  invalid: "Profildaten sind ungültig.",
} as const;
