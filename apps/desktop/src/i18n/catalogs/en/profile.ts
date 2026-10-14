import { commandErrorMessage } from "../../commandErrors";
export const profileMessages = {
  editProfile: "Edit profile",
  displayName: "Display name",
  about: "About",
  status: "Status",
  statusHint: "Shown next to your name; never presence.",
  saveFailed: (code: string) =>
    commandErrorMessage("en", code, "profile.saveFailed"),
  invalid: "Profile details are invalid.",
} as const;
