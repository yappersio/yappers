export const inboxMessages = {
  buddyNotificationBody: "Adicionar essa pessoa também?",
  unread: "Não lidas",
  approved: "Aprovado",
  confirmRequest: (actor: string, space: string) => (space ? `${actor} / ${space}` : actor),
  title: "Notificações",
  empty: "Nenhuma notificação nova",
  markAll: "Marcar todas como lidas",
  markUnread: "Marcar como não lida",
  remove: "Remover notificação",
  read: "Marcar como lida",
  today: "Hoje",
  earlier: "Mais cedo",
  older: "Mais antigas",
  allNotifications: "Todas as notificações",
  accept: "Aceitar",
  decline: "Recusar",
  approve: "Aprovar",
  call: "Ligar de volta",
  videoCall: "Chamar de volta por vídeo",
  recheck: "Verificar de novo",
  open: "Abrir",
  now: "Agora",
  always: "Sempre ativado",
  categories: "Categorias de notificação",
  reactions: "Reações às minhas mensagens",
  voice: "Atividade de voz dos amigos",
  inviteBackground: "Mantenha Mensagens ativadas para receber convites com o app fechado.",
  failed: "Não foi possível concluir. Tente de novo.",
  storage: "Não foi possível salvar as notificações neste dispositivo",
  delivery: "Registro de entrega",
  diagnostics: "Diagnósticos",
  category: (
    key: "friends" | "spaces" | "messages" | "calls" | "security" | "backup" | "files" | "app",
  ) =>
    (
      ({
        friends: "Amigos",
        spaces: "Spaces",
        messages: "Mensagens",
        calls: "Chamadas",
        security: "Segurança",
        backup: "Backups",
        files: "Arquivos",
        app: "App",
      }) as Record<string, string>
    )[key],
  outcome: (
    key:
      | "accepted"
      | "declined"
      | "handled"
      | "read"
      | "returned"
      | "joined"
      | "added"
      | "verified"
      | "gone"
      | "dismissed",
  ) =>
    (
      ({
        accepted: "Aceito",
        declined: "Recusado",
        handled: "Tratado em outro lugar",
        read: "Lida",
        returned: "Ligou de volta",
        joined: "Space aberto",
        added: "Adicionado",
        verified: "Verificado",
        gone: "Não está mais esperando",
        dismissed: "Agora não",
      }) as Record<string, string>
    )[key],
};
export const inboxTitles = {
  reportReceived: "Denúncia recebida",
  friendRequest: (a: string) => `${a} quer ser seu amigo`,
  friendAccepted: (a: string) => `${a} agora é seu amigo`,
  messageRequest: (a: string) => `${a} enviou uma solicitação de mensagem`,
  joinRequest: (a: string) => `${a} quer entrar`,
  joinApproved: "Sua solicitação de entrada foi aprovada",
  joinDeclined: "Sua solicitação de entrada foi recusada",
  spaceInvite: (a: string) => `${a} convidou você`,
  roleChanged: "Seu cargo no Space mudou",
  ownershipOffered: (a: string) => (a ? `${a} ofereceu a propriedade a você` : "Você recebeu uma oferta de propriedade"),
  spaceRemoved: "Seu acesso ao Space terminou",
  mention: (a: string, n: number) => (n > 1 ? `${n} novas menções` : `${a} mencionou você`),
  reply: (a: string, n: number) => (n > 1 ? `${n} novas respostas` : `${a} respondeu a você`),
  roleMention: (a: string, n: number) =>
    n > 1 ? `${n} novas menções ao grupo` : `${a} mencionou seu grupo`,
  directMessage: (a: string, n: number) =>
    n > 1 ? `${a}: ${n} novas mensagens` : `${a} enviou uma mensagem`,
  channelMessage: (a: string) => `${a} publicou no canal`,
  reaction: (a: string) => (a ? `${a} reagiu à sua mensagem` : "Uma nova reação à sua mensagem"),
  missedCall: (a: string) => `${a}: chamada perdida`,
  missedVideoCall: (a: string) => `${a}: chamada de vídeo perdida`,
  voiceActivity: (a: string) => `${a} está na voz`,
  screenShare: (a: string) => `${a} está compartilhando a tela`,
  historyRequest: (a: string) => `${a} pede seu histórico de conversa`,
  historyRequestedElsewhere: (a: string) => `O histórico de conversa com ${a} foi pedido em outro lugar`,
  deviceAdded: "Um novo dispositivo foi adicionado à sua conta",
  deviceRemoved: "Um dispositivo foi removido da sua conta",
  accountRestored: "Sua conta foi restaurada em um novo dispositivo",
  buddyPicked: (a: string) => `${a} fez de você um amigo de confiança`,
  backupStale: "Verifique seu backup de novo",
  backupFound: "O backup da sua conta foi encontrado",
  downloadComplete: "Download concluído",
  downloadFailed: "Falha no download",
  updateAvailable: "Uma atualização está pronta",
  deliveryDegraded: "A entrega para amigos off-line pode atrasar",
  oldDataReminder: "Seus dados antigos ainda estão neste dispositivo",
};
export const backupBuddyMessages = {
  title: "Amigo de confiança",
  action: (name: string) => `Adicionar ${name} como amigo de confiança`,
  actionShort: "Adicionar como amigo de confiança",
  manage: "Configurações de amigo de confiança",
  stop: "Remover",
  benefit:
    "Vocês guardam o backup criptografado um do outro; qualquer um de vocês pode restaurar a partir do outro.",
  enable: "Os backups de amigos também serão ativados.",
  stopTitle: "Remover amigo de confiança",
  stopDescription: "Este amigo não será mais um amigo de confiança.",
  done: "Amigo de confiança adicionado",
  stopped: "Amigo de confiança removido",
  alreadyKnown: "Essa mudança já estava aplicada.",
  stale: "Já existe uma declaração de confiança mais recente. Atualize e tente de novo.",
  states: {
    none: (name: string) => `${name} ainda não é um amigo de confiança`,
    requested: (name: string) => `${name} pediu para vocês serem amigos de confiança`,
    trusted: (name: string) => `Aguardando ${name} confiar em você também`,
    mutual: (name: string) => `${name} vai guardar seu backup; ainda não verificado`,
    verified: (name: string) => `${name} guarda seu backup, verificado`,
  },
  addBack: "Adicionar de volta",
  tagWaiting: "Aguardando essa pessoa",
  tag: "Confiança",
  protectedBy: (names: string) => `Protegido por ${names}`,
  youProtect: (names: string) => `Você protege ${names}`,
  nudge: "Faça backup com um amigo",
  nudgeAction: "Configurar",
  notFriend: "Tornem-se amigos primeiro",
  failed: "Não foi possível atualizar seu amigo de confiança. Tente de novo.",
};
