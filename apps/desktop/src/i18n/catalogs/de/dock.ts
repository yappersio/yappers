import type { DeviceSnapshot } from "../../../bridge/backend";

export const dockMessages = {
  devices: "Personen und Geräte",
  localDevice: "Dieses Gerät",
  deviceState: (state: DeviceSnapshot["status"]): string => {
    switch (state) {
      case "active":
        return "Aktiv";
      case "pending":
        return "Nicht gekoppelt";
      case "revoked":
        return "Entfernt";
      case "conflict":
        return "Konflikt";
      case "inactive":
        return "Inaktiv";
    }
  },
  newGroup: "Neue Gruppe",
  renameGroupTitle: "Gruppenname",
  groupName: "Gruppenname",
  groupNameInvalid: "Gib einen Gruppennamen ein.",
  groupRenameFailed: "Der Gruppenname konnte auf diesem Gerät nicht gespeichert werden.",
  saveGroupName: "Gruppenname speichern",
  folderArt: "Ordnersymbol oder -foto ändern",
  folderArtTitle: (name: string): string => `Ordnerbild: ${name}`,
  folderArtLocal: "Auf diesem Gerät gespeichert.",
  folderUseIcon: "Symbol verwenden",
  folderChoosePhoto: "Foto auswählen",
  folderUsePhoto: "Foto verwenden",
  folderArtFailed: "Das Ordnerbild konnte auf diesem Gerät nicht gespeichert werden.",
  folderResetArt: "Ordnerbild zurücksetzen",
  folderResetArtDetail: "Das eigene Symbol oder Foto dieses Ordners auf diesem Gerät entfernen?",
} as const;
