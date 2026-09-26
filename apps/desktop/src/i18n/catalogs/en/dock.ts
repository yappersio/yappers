import type { DeviceSnapshot } from "../../../bridge/backend";

export const dockMessages = {
  devices: "People and devices",
  localDevice: "This device",
  device: (generation: number, id: string) =>
    `Device generation ${generation}, ${id}`,
  deviceState: (state: DeviceSnapshot["status"]): string => {
    switch (state) {
      case "active":
        return "Active";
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
} as const;
