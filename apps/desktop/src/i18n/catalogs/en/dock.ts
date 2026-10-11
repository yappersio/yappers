import type { DeviceSnapshot } from "../../../bridge/backend";

export const dockMessages = {
  devices: "People and devices",
  localDevice: "This device",
  deviceState: (state: DeviceSnapshot["status"]): string => {
    switch (state) {
      case "active":
        return "Active";
      case "pending":
        return "Pairing not finished";
      case "revoked":
        return "Revoked";
      case "conflict":
        return "Conflict";
      case "inactive":
        return "Inactive";
    }
  },
  newGroup: "New group",
  renameGroupTitle: "Rename group",
  groupName: "Group name",
  groupNameInvalid: "Enter a group name.",
  groupRenameFailed: "Group name could not be saved on this device.",
  saveGroupName: "Save group name",
  folderArt: "Change folder icon or photo",
  folderArtTitle: (name: string): string => `Folder image: ${name}`,
  folderArtLocal: "Saved on this device.",
  folderUseIcon: "Use icon",
  folderChoosePhoto: "Choose photo",
  folderUsePhoto: "Use photo",
  folderArtFailed: "The folder image could not be saved on this device.",
  folderResetArt: "Reset folder image",
  folderResetArtDetail: "Remove this folder's custom icon or photo on this device?",
} as const;
