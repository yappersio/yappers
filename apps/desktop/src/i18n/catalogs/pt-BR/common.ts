export const commonMessages = {
  appName: "Yappers",
  close: "Fechar",
  back: "Voltar",
  details: "Detalhes",
  save: "Salvar",
  cancel: "Cancelar",
  retry: "Tentar de novo",
  loading: "Carregando",
  clear: "Limpar",
  notifications: "Notificações",
  toastCount: (count: number) => `\u00d7${count}`,
  resizePanel: "Redimensionar painel",
  unknownPeer: "Pessoa desconhecida",
  keys: {
    ctrl: "Ctrl",
  },
  textEditing: {
    menuLabel: "Ações de edição de texto",
    undo: "Desfazer",
    cut: "Recortar",
    copy: "Copiar",
    paste: "Colar",
    pasteFailed: "Não foi possível colar. Use Ctrl+V.",
    selectAll: "Selecionar tudo",
  },
  dialog: {
    discardTitle: "Descartar mudanças?",
    discardDescription: "Suas mudanças não foram salvas.",
    discard: "Descartar mudanças",
    keepEditing: "Continuar editando",
  },
  confirm: {
    invalidated: "Esse item não existe mais.",
  },
  windowMenu: {
    label: "Janela",
    restore: "Restaurar",
    minimize: "Minimizar",
    maximize: "Maximizar",
    close: "Fechar",
  },
  generation: (value: number) => `Geração ${value}`,
  infoTips: {
    relay: {
      label: "O que é um servidor de relay?",
      text: "Quando seu dispositivo não consegue alcançar alguém diretamente, um servidor de relay repassa o tráfego criptografado. Ele não consegue ler nada. Qualquer pessoa pode operar o próprio relay independente.",
    },
    spaceRelays: {
      label: "O que são servidores de relay de Space?",
      text: "Servidores de relay que este Space sugere aos membros. Suas próprias configurações de conexão vêm sempre primeiro.",
    },
    mailbox: {
      label: "O que é a caixa de correio?",
      text: "Guarda mensagens criptografadas para você enquanto o Yappers está fechado e as entrega quando você volta. Ela não consegue lê-las. Qualquer pessoa pode operar e usar o próprio servidor de caixa de correio.",
    },
    contribution: {
      label: "O que são cópias?",
      text: "Seu dispositivo mantém cópias criptografadas dos arquivos de Space que você abre e as repassa a outros membros, para que os arquivos ainda abram quando quem os enviou estiver off-line. Arquivos de mensagens diretas nunca são repassados.",
    },
    privateMode: {
      label: "O que é o modo privado?",
      text: "O modo privado envia tudo por servidores de relay, para que ninguém veja seu endereço IP. Chamadas e compartilhamentos de tela podem perder qualidade. Qualquer pessoa pode operar o próprio relay independente.",
    },
    trustedFriend: {
      label: "O que é um amigo de confiança?",
      text: "Se você perder o acesso aos seus dispositivos, pode recuperar os backups que seu amigo guarda depois de entrar com suas palavras de recuperação. Os backups são atualizados regularmente.",
    },
    trustedPending: {
      label: "O que está faltando?",
      text: (name: string) =>
        `Assim que ${name} também fizer de você um amigo de confiança, você poderá baixar seus dados dos seus amigos se perder o acesso aos seus dispositivos.`,
    },
    mirror: {
      label: "O que é um espelho?",
      text: "Um dispositivo espelho mantém as mensagens e os arquivos do Space e os serve aos membros, para que o Space continue disponível quando outras pessoas estiverem off-line.",
    },
    spaceWaker: {
      label: "O que acontece ao despertar membros adormecidos?",
      text: "Este dispositivo observa novas atividades no Space e pede à caixa de correio de cada membro adormecido um despertar sem conteúdo. Os celulares deles buscam e mostram o aviso por conta própria. Só o proprietário de um Space, um administrador ou um espelho pode fazer isso.",
    },
    cache: {
      label: "O que é o cache?",
      text: "Arquivos de outras pessoas que você abriu em Spaces, mantidos neste dispositivo para abrirem imediatamente na próxima vez. Os arquivos das suas conversas ficam separados.",
    },
    devicePairing: {
      label: "O que é o pareamento de dispositivos?",
      text: "O pareamento adiciona outro celular ou computador à sua conta. Suas conversas e Spaces vêm junto, e você pode removê-lo a qualquer momento.",
    },
    accountId: {
      label: "O que é o ID da conta?",
      text: "O ID permanente da sua conta. Compartilhe-o para adicionar amigos, configurar seus próprios servidores ou pedir suporte. Ele nunca muda.",
    },
    theme: {
      label: "O que é um tema?",
      text: "Um arquivo de tema muda as cores de um layout integrado. Ele pode mudar cores e algumas escolhas de estrutura, nunca o layout, o comportamento ou as superfícies de segurança do app.",
    },
  },
  units: {
    byte: "B",
    kibibyte: "KB",
    mebibyte: "MB",
    gibibyte: "GB",
    tebibyte: "TB",
    mebibytesPerSecond: "MiB/s",
    day: "dias",
  },
  fileFilters: {
    zip: "Arquivo ZIP",
    text: "Texto",
    backup: "Backup da conta do Yappers",
  },
} as const;
