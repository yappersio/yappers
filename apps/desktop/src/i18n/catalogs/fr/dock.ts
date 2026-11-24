import type { DeviceSnapshot } from "../../../bridge/backend";

export const dockMessages = {
  devices: "Personnes et appareils",
  localDevice: "Cet appareil",
  deviceState: (state: DeviceSnapshot["status"]): string => {
    switch (state) {
      case "active":
        return "Actif";
      case "pending":
        return "Non associé";
      case "revoked":
        return "Révoqué";
      case "conflict":
        return "Conflit";
      case "inactive":
        return "Inactif";
    }
  },
  newGroup: "Nouveau groupe",
  renameGroupTitle: "Nom du groupe",
  groupName: "Nom du groupe",
  groupNameInvalid: "Saisis un nom de groupe.",
  groupRenameFailed: "Impossible d'enregistrer le nom du groupe sur cet appareil.",
  saveGroupName: "Enregistrer le nom du groupe",
  folderArt: "Changer l'icône ou la photo du dossier",
  folderArtTitle: (name: string): string => `Image du dossier : ${name}`,
  folderArtLocal: "Enregistrée sur cet appareil.",
  folderUseIcon: "Utiliser l'icône",
  folderChoosePhoto: "Choisir une photo",
  folderUsePhoto: "Utiliser la photo",
  folderArtFailed: "Impossible d'enregistrer l'image du dossier sur cet appareil.",
  folderResetArt: "Réinitialiser l'image du dossier",
  folderResetArtDetail: "Retirer l'icône ou la photo personnalisée de ce dossier sur cet appareil ?",
} as const;
