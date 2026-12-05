import { commandErrorMessage } from "../../commandErrors";
/**
 * How a message's text shows (test round 1, wave 4): the markup, links, mentions, Space invitation
 * cards, link embeds and the line a reply quotes, and the Settings > Privacy group that governs
 * links and previews.
 */
export const messageBodyMessages = {
  unknownChannelChip: "#canal-desconhecido",
  unknownChannelLabel: "Um canal que você não pode ver",
  markup: {
    spoilerHidden: "Spoiler, oculto. Pressione para revelar.",
    codeLabel: (language: string | null) => (language === null ? "Código" : `Código, ${language}`),
    copyCode: "Copiar código",
    codeCopied: "Copiado",
    codeCopyFailed: "Não foi possível copiar o código.",
  },

  // The question a link asks before it opens.
  link: {
    confirmTitle: "Abrir este link?",
    confirmDescription: "Abre no seu navegador. Abra apenas links em que você confia.",
    confirmLabel: "Abrir link",
    openFailed: "Não foi possível abrir o link.",
    asciiForm: (host: string) =>
      `O nome usa letras que podem parecer outras. Os navegadores veem ${host}.`,
    credentials:
      "O site real é a parte em negrito depois do “@”.",
    trustLabel: (host: string) => `Confiar em ${host}`,
    trustDescription:
      "Links para este site abrem sem perguntar. Desfaça em Configurações > Privacidade.",
  },

  // A Space invitation link inside the text (the card under it says the rest).
  spaceLink: {
    label: "Link de convite do Space",
  },

  // The card under a message that holds a Space invitation link.
  invite: {
    title: "Convite de Space",
    sent: "Convite enviado",
    kind: (kind: "invite" | "join" | "code") =>
      kind === "invite" ? "Link de convite pessoal" : kind === "join" ? "Link de entrada do Space" : "Link com código do Space",
    waiting: "Procurando este convite…",
    members: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "membro" : "membros"}`;
    },
    online: (count: number) => `${count} on-line`,
    invitedBy: (name: string, kind: "invite" | "join" | "code") =>
      kind === "invite" ? `Convidado por ${name}` : `Compartilhado por ${name}`,
    needsApproval: "Entrar exige aprovação",
    expires: (when: string) => `Expira ${when}`,
    join: "Entrar",
    open: "Abrir",
    retry: "Tentar de novo",
    loadPreview: "Carregar prévia",
    loadHint: "Link privado. Carregue a prévia.",
    joinLabel: (name: string) => `Entrar em ${name}`,
    openLabel: (name: string) => `Abrir ${name}`,
    member: "Você é membro",
    states: {
      expired: "Expirou",
      revoked: "Revogado",
      notForYou: "Não é para você",
      invalid: "Inválido",
      unreachable: "Inacessível",
      needsUpdate: "Precisa de atualização",
    },
    details: {
      expired: "Este convite expirou.",
      revoked: "Ele foi retirado.",
      notForYou: "Ele foi criado para outra pessoa.",
      invalid: "Este não é um link de convite válido.",
      unreachable: "Não foi possível alcançar ninguém para verificá-lo.",
      needsUpdate: "O dispositivo que o compartilhou precisa atualizar o Yappers para isso.",
    },
  },

  // Press-to-play YouTube and provider embeds, and the sender's link preview card.
  embed: {
    playVideo: "Reproduzir vídeo",
    loadPlayer: "Carregar player do Spotify",
    providerTitle: (provider: string) => `Player do ${provider}`,
    providerPlayer: (provider: string) => `Player do ${provider}`,
    twitchUnsupported: "A Twitch não pode ser reproduzida aqui. Abra no navegador.",
    spotifyManualPlay: "O Spotify exige Reproduzir dentro do player dele depois de carregar.",
    stopVideo: "Parar",
    openInBrowser: "Abrir no navegador",
    openLink: (title: string) => `Abrir ${title}`,
  },

  // The line above a reply.
  reply: {
    deleted: "A mensagem original foi excluída",
    missing: "Mensagem original indisponível",
    attachment: "Anexo",
    noText: "Mensagem",
    quoteLabel: (author: string, excerpt: string) =>
      `Resposta a ${author}: ${excerpt}. Ir para a mensagem.`,
    jumpFurther: "Essa mensagem está mais atrás.",
    keepLoading: "Continuar carregando",
    jumpMissing: "Essa mensagem não está mais aqui.",
    jumpFailed: "Não foi possível abrir essa mensagem.",
    retry: "Tentar de novo",
  },

  // Settings > Privacy: link previews and the sites whose links open without asking.
  settings: {
    groupTitle: "Prévias de links",
    groupDescription: "Prévias dos links que você envia e recebe.",
    previews: "Usar prévias de links",
    previewsDescription: "Os links que você envia ganham uma prévia criada pelos servidores do Yappers: o site vê o servidor, nunca o seu endereço. O servidor vê o link quando você o envia. Quem lê não contata o site. Você também vê as prévias que outros enviam.",
    previewsPrivate: "No modo privado, nenhuma prévia é criada para os seus links. Você continua vendo as que outros enviam.",
    previewsUnavailable: "Não foi possível ler as configurações de prévia de links.",
    previewsSaveFailed: (code: string): string => commandErrorMessage("pt-BR", code),
    trustedTitle: "Sites confiáveis",
    trustedDescription: "Links para estes sites abrem sem perguntar.",
    trustedEmpty: "Nenhum site confiável ainda. Escolha “Confiar” quando um link pedir para abrir.",
    untrust: (host: string) => `Parar de confiar em ${host}`,
    untrustConfirmTitle: (host: string) => `Parar de confiar em ${host}?`,
    untrustConfirmDescription: "Links para este site vão perguntar antes de abrir neste dispositivo.",
    untrustConfirmAction: "Parar de confiar",
  },
} as const;
