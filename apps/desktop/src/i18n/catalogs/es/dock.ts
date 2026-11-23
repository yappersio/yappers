import type { DeviceSnapshot } from "../../../bridge/backend";

export const dockMessages = {
  devices: "Personas y dispositivos",
  localDevice: "Este dispositivo",
  deviceState: (state: DeviceSnapshot["status"]): string => {
    switch (state) {
      case "active":
        return "Activo";
      case "pending":
        return "Sin emparejar";
      case "revoked":
        return "Revocado";
      case "conflict":
        return "Conflicto";
      case "inactive":
        return "Inactivo";
    }
  },
  newGroup: "Grupo nuevo",
  renameGroupTitle: "Nombre del grupo",
  groupName: "Nombre del grupo",
  groupNameInvalid: "Escribe un nombre de grupo.",
  groupRenameFailed: "No se pudo guardar el nombre del grupo en este dispositivo.",
  saveGroupName: "Guardar nombre del grupo",
  folderArt: "Cambiar el icono o la foto de la carpeta",
  folderArtTitle: (name: string): string => `Imagen de la carpeta: ${name}`,
  folderArtLocal: "Guardada en este dispositivo.",
  folderUseIcon: "Usar icono",
  folderChoosePhoto: "Elegir foto",
  folderUsePhoto: "Usar foto",
  folderArtFailed: "No se pudo guardar la imagen de la carpeta en este dispositivo.",
  folderResetArt: "Restablecer la imagen de la carpeta",
  folderResetArtDetail: "¿Quitar el icono o la foto personalizados de esta carpeta en este dispositivo?",
} as const;
