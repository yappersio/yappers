import type { DeviceSnapshot } from "../../../bridge/backend";

export const dockMessages = {
  devices: "Pessoas e dispositivos",
  localDevice: "Este dispositivo",
  deviceState: (state: DeviceSnapshot["status"]): string => {
    switch (state) {
      case "active":
        return "Ativo";
      case "pending":
        return "Não pareado";
      case "revoked":
        return "Revogado";
      case "conflict":
        return "Conflito";
      case "inactive":
        return "Inativo";
    }
  },
  newGroup: "Novo grupo",
  renameGroupTitle: "Nome do grupo",
  groupName: "Nome do grupo",
  groupNameInvalid: "Digite um nome para o grupo.",
  groupRenameFailed: "Não foi possível salvar o nome do grupo neste dispositivo.",
  saveGroupName: "Salvar nome do grupo",
  folderArt: "Mudar ícone ou foto da pasta",
  folderArtTitle: (name: string): string => `Imagem da pasta: ${name}`,
  folderArtLocal: "Salva neste dispositivo.",
  folderUseIcon: "Usar ícone",
  folderChoosePhoto: "Escolher foto",
  folderUsePhoto: "Usar foto",
  folderArtFailed: "Não foi possível salvar a imagem da pasta neste dispositivo.",
  folderResetArt: "Redefinir imagem da pasta",
  folderResetArtDetail: "Remover o ícone ou a foto personalizada desta pasta neste dispositivo?",
} as const;
