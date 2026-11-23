import { commandErrorMessage } from "../../commandErrors";
export const profileMessages = {
  editProfile: "Editar perfil",
  displayName: "Nome de exibição",
  about: "Sobre",
  status: "Status",
  statusHint: "Aparece ao lado do seu nome; não é seu status on-line.",
  saveFailed: (code: string) =>
    commandErrorMessage("pt-BR", code, "profile.saveFailed"),
  invalid: "Os dados do perfil são inválidos.",
} as const;
