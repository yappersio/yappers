import { commandErrorMessage } from "../../commandErrors";
/**
 * The words for a short-code failure (plan slice FF1), or null for any other
 * code; People's and Spaces' error messages ask this first.
 */
export function shortCodeErrorMessage(code: string): string | null {
  return code.startsWith("code_") || ["own_friend_code", "space_codes_full", "member_friend_code_unavailable",
    "member_unreachable", "member_invite_timeout", "member_friend_requests_refused", "member_invite_busy",
    "short_code_failed"].includes(code)
    ? commandErrorMessage("pt-BR", code, "shortCodes.shortCodeErrorMessage") : null;
}

export const shortCodesMessages = {
  scanQr: "Escanear código QR",
  scanFriendTitle: "Escanear o QR de um amigo",
  scanSpaceTitle: "Escanear o QR de um Space",
  scanPairTitle: "Escanear o código do novo dispositivo",
  scanJoinTitle: "Escanear o código no seu outro dispositivo",
  scanHint: "Aponte a câmera para o código. Confira o campo antes de confirmar.",
  scanPermissionDenied: "O acesso à câmera é necessário para escanear. Permita nas configurações do Android ou cole o código.",
  iosScanPermissionDenied: "O acesso à câmera é necessário para escanear. Permita nos Ajustes do iOS ou cole o código.",
  scanTimeout: "O leitor fechou após cinco minutos. Você pode abri-lo de novo.",
  scanUnavailable: "A câmera não conseguiu ler. Tente de novo ou cole o código.",
  scanUnsupported: "Este código QR não pertence a esta tela. Escaneie o tipo certo de código.",
  friendCodeTitle: "Seu código de amigo",
  friendCodeDetail: "Qualquer pessoa com este código pode enviar uma solicitação de amizade. Ele muda todos os dias.",
  friendCodePreparing: "Preparando seu código de amigo…",
  friendCodeRetry: "Tentar de novo",
  codeStepPreparing: "Preparando seu código…",
  codeStepPublishing: "Publicando seu código…",
  codeSlow: "Está demorando mais que o normal. Confira sua conexão.",
  connecting: "Conectando à rede…",
  friendCodeQrTitle: "QR do código de amigo",
  friendCodeQrDetail: "Este QR não expira. Compartilhe apenas com quem você quer ouvir.",
  friendLinkLabel: "Link de amigo",
  fullInviteShow: "Link completo",
  fullInviteHide: "Ocultar link completo",
  fullInviteDetail: "Funciona mesmo quando o código não pode ser consultado.",
  changeLink: "Mudar link",
  changeLinkTitle: "Mudar seu link de amigo?",
  changeLinkDetail:
    "O link e o QR antigos param de funcionar em breve. Seus amigos continuam.",
  copyCode: "Copiar código",
  copyLink: "Copiar link",
  copied: "Copiado",
  copyFailed: "Não foi possível copiar para a área de transferência.",
  showQr: "Mostrar QR",
  codeQr: (code: string) => `QR de ${code}`,
  changeCode: "Mudar código",
  changeCodeTitle: "Mudar seu código de amigo?",
  changeCodeDetail:
    "O código antigo para de funcionar em breve. Seus amigos continuam.",
  changeCodeConfirm: "Mudar código",
  friendFieldLabel: "Código de amigo ou convite",
  friendFieldHint: "Um código de amigo parece 4XH2K-9MQ7R ou começa com YAPPERS:. Um convite longo também funciona.",
  findPerson: "Buscar",
  previewQuestion: "É quem você espera?",
  messageFriend: "Enviar mensagem",
  previewUnnamed: "Nenhum nome compartilhado",
  friendFieldRequired: "Digite um código de amigo ou cole um convite.",
  wrongKindInFriendField: "Esse é um código de Space. Use-o em Entrar com um código ou link.",
  spaceFieldLabel: "Código de convite ou link",
  spaceFieldHint: "Cole um código curto como 4XH2K-9MQ7R, um código que começa com YAPPERS: ou um link de entrada.",
  wrongKindInSpaceField: "Esse é um código de amigo. Use-o em Adicionar pessoa.",
  memberRequestSent: (name: string) => `Solicitação de amizade enviada para ${name}.`,
  memberRequestFailed: (name: string) => `Não foi possível enviar uma solicitação de amizade para ${name}`,
  dismiss: "Dispensar",
} as const;
