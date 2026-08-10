import type { DeviceSnapshot } from "../../../bridge/backend";

export const dockMessages = {
  navigation: "Hub Dock",
  collapse: "Collapse Dock",
  expand: "Expand Dock",
  home: "Home",
  people: "People",
  messages: "Messages",
  spaces: "Spaces",
  devicesDestination: "Devices",
  settings: "Settings",
  activity: "Network activity",
  openActivityFromDock: "Open Network activity from Dock",
  devices: "People and devices",
  contact: (name: string) => `Message ${name} from Dock`,
  acceptedContact: "Accepted person",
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
  manage: (label: string) => `Manage ${label}`,
  pin: "Pin",
  unpin: "Unpin",
  moveUp: "Move up",
  moveDown: "Move down",
  moveToNewGroup: "Move to new group",
  moveToGroup: (label: string) => `Move to ${label}`,
  removeFromGroup: "Remove from group",
  newGroup: "New group",
  group: (label: string) => `${label} group`,
  renameGroup: (label: string) => `Rename ${label}`,
  groupName: "Group name",
  saveGroupName: "Save group name",
  cancelGroupRename: "Cancel group rename",
  more: "More Dock items",
  layoutLoading: "Loading Dock layout",
  layoutError: "Local layout could not be saved.",
  retryLayout: "Retry saving local layout",
} as const;
