import { platformVaultErrorMessage } from "./feedback";

export const profileMessages = {
  editProfile: "Edit profile",
  displayName: "Display name",
  about: "About",
  status: "Status",
  saveFailed: (code: string) =>
    platformVaultErrorMessage(code) ?? "Profile could not be saved.",
  invalid: "Profile details are invalid.",
} as const;
