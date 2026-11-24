// Settings > Help: "if X happens, then Y" answers for the situations that follow from how
// Yappers works (no central server, a mailbox for direct messages, Spaces shared between
// members' devices, several devices per account, friend and file backups). Each topic is
// one group of the page; each entry is one question (`q`) and its short answer (`a`).
// Every answer is checked against the app's behaviour; see `help.test.ts` for the shape rules.

export const helpMessages = {
  title: "Ajuda",
  description: "O que acontece em situações comuns, e o que você pode fazer.",
  topics: {
    messages: {
      title: "Mensagens off-line",
      entries: {
        friendOffline: {
          q: "Se seu amigo estiver off-line",
          a: "Sua mensagem espera na caixa de correio dele por até 30 dias e chega quando ele abrir o Yappers. Sua cópia fica no seu dispositivo, e o Yappers continua tentando enquanto estiver aberto.",
        },
        youAway: {
          q: "Se você ficou fora por um tempo",
          a: "As mensagens diretas enviadas para você esperam na sua caixa de correio por até 30 dias. As mensagens de Space vêm dos membros que estão on-line quando você volta.",
        },
        spaceQuiet: {
          q: "Se mais ninguém em um Space estiver on-line",
          a: "As mensagens de Space viajam entre os dispositivos dos membros, sem servidor no meio. As novas chegam quando um membro que as tem fica on-line. Um dispositivo definido como espelho do Space as mantém disponíveis.",
        },
        mailboxFull: {
          q: "Se uma caixa de correio disser que está cheia",
          a: "Você só vê \"A caixa de correio está cheia.\" quando aquele servidor realmente está sem espaço, não porque muitas pessoas se cadastraram. Espere o operador liberar espaço, ou mude a caixa de correio em Configurações.",
        },
        selfHostedPush: {
          q: "Se você usar seu próprio servidor de caixa de correio",
          a: "As notificações de despertar também funcionam com ele. Seu servidor se apresenta ao serviço de push com uma mensagem assinada por ele, então ninguém precisa adicioná-lo a uma lista. Um push nunca carrega o conteúdo da mensagem.",
        },
        wake: {
          q: "Se uma notificação de despertar chegar",
          a: "Ela só diz que uma mensagem ou chamada está esperando. Não traz remetente, texto, contagem de não lidas nem link; o Yappers busca a cópia na sua caixa de correio e a abre no seu dispositivo.",
        },
        delivery: {
          q: "Se uma mensagem disser Enviada, mas não Entregue",
          a: "Enviada significa que sua caixa de correio recebeu a cópia ou que uma conexão direta a aceitou. Entregue significa que um dos dispositivos da pessoa confirmou que ela chegou. Lida vem de um recibo da caixa de correio; um recibo direto de amigo não tem Lida.",
        },
        editDelete: {
          q: "Se você editar ou excluir uma mensagem",
          a: "Uma edição substitui o texto para todos, e a edição mais nova vence. Excluir remove a mensagem do outro lado também quando a mudança chega até ele, embora um dispositivo que já a tenha possa mantê-la até então.",
        },
      },
    },
    devices: {
      title: "Dispositivos",
      entries: {
        addDevice: {
          q: "Se você adicionar um novo dispositivo",
          a: "Mostre um código em um dispositivo conectado: um celular escaneia o QR, um computador digita o código curto. O código funciona uma vez e expira após 5 minutos. O novo dispositivo então se atualiza sozinho.",
        },
        wordsDiffer: {
          q: "Se as quatro palavras não coincidirem",
          a: "Escolha \"Elas não coincidem\". Outra pessoa pode ter visto seu código. Comece de novo com um código novo e mantenha-o fora de compartilhamentos de tela e fotos.",
        },
        removeDevice: {
          q: "Se você remover um dispositivo",
          a: "Ele é desconectado e para de receber novas mensagens, mas não é possível apagar o que ele já tem. Remover exige o gerenciamento da conta, que você ativa com suas palavras de recuperação.",
        },
        readSync: {
          q: "Se você ler uma conversa em um dispositivo",
          a: "Seus outros dispositivos mostram que ela foi lida também, e as notificações dela somem lá, mesmo em um dispositivo que estava off-line na hora. Isso vale para os seus 128 canais mais recentes; os mais antigos se atualizam quando seus dispositivos se encontram.",
        },
        longOffline: {
          q: "Se um dispositivo ficou off-line por muito tempo",
          a: "Ele se atualiza pelos seus outros dispositivos, pela sua caixa de correio e pelos membros do Space quando volta. Depois de 30 dias sem ser visto, aparece como inativo, mas ainda pode ler novas mensagens até você removê-lo.",
        },
        deviceLimit: {
          q: "Se você adicionar um 33º dispositivo",
          a: "Uma conta pode ter 32 dispositivos ativos por vez. Remova um que você não usa mais antes de parear outro; o dispositivo antigo não consegue apagar o que já tem.",
        },
        removeCleanup: {
          q: "Se você remover um dispositivo, dá para excluir o que ele enviou",
          a: "A remoção impede que ele receba qualquer coisa nova, mas não consegue apagar o que ele já guarda. O diálogo pode excluir mensagens que ele enviou na última hora, dia ou semana, para todos, em lotes espaçados.",
        },
        historyMissing: {
          q: "Se um novo dispositivo não mostrar mensagens antigas",
          a: "O histórico de mensagens fica nos dispositivos, não em um servidor, então um novo dispositivo sem outro dispositivo on-line começa vazio. Em uma conversa, Solicitar histórico pede àquele amigo que compartilhe a cópia dele; ele aprova uma vez, e o acesso dura 7 dias.",
        },
      },
    },
    backup: {
      title: "Backup e recuperação",
      entries: {
        recoveryWords: {
          q: "Suas palavras de recuperação",
          a: "Qualquer pessoa com suas 12 ou 24 palavras controla sua conta, então mantenha-as em segredo e off-line. Digitá-las em um teclado turco funciona normalmente.",
        },
        buddies: {
          q: "O que um amigo de confiança faz",
          a: "Um amigo de confiança guarda uma cópia criptografada dos seus amigos, Spaces e configurações, e você guarda a dele. Nenhum dos dois consegue ler a cópia do outro, e as mensagens não estão nela. Se ninguém verificar sua cópia por 14 dias, o Yappers avisa.",
        },
        restoreWords: {
          q: "Se você restaurar com suas palavras de recuperação",
          a: "As palavras trazem sua conta de volta. Amigos, Spaces e configurações vêm de outro dispositivo, do backup de um amigo de confiança ou de um arquivo de backup.",
        },
        startEmpty: {
          q: "Se você escolher Começar vazio",
          a: "Você entra na conta na hora. Seus amigos mantêm seu backup antigo por enquanto, e os backups deste dispositivo esperam até você decidir o que fazer com ele.",
        },
        replaceEarlier: {
          q: "Se o Yappers pedir para substituir seu backup anterior",
          a: "Seus amigos ainda têm o backup de antes da restauração. Substituir o exclui, e tudo o que existir só nele se perde de vez, por isso o Yappers pergunta antes.",
        },
        noBackup: {
          q: "Se você restaurar sem nenhum backup",
          a: "Os amigos que você tinha antes da última inicialização do Yappers no seu dispositivo antigo encontram você de novo quando abrem o Yappers em até 7 dias: em cerca de um minuto, ou até 6 minutos se o app deles já estava aberto. Um amigo adicionado depois disso pode precisar de uma nova solicitação.",
        },
        noBackupSpaces: {
          q: "Se você restaurar sem backup, o que acontece com seus Spaces",
          a: "Eles voltam sozinhos: de um registro guardado na sua caixa de correio, dos amigos quando você se reconecta, ou de uma cópia criptografada em um diretório público. Cada um aparece como possível até o Space confirmar que você ainda é membro.",
        },
        restoreServersDown: {
          q: "Se os servidores do Yappers estiverem fora do ar durante uma restauração",
          a: "Os amigos ainda podem trazer seus Spaces de volta quando você se reconectar. A cópia do diretório público dura cerca de 2 horas e é atualizada por um dos seus dispositivos on-line. No modo privado, ela só é enviada pelos relays do próprio Yappers.",
        },
        fileBackup: {
          q: "Se você usar um arquivo de backup",
          a: "Exportar backup salva uma cópia criptografada dos seus amigos, Spaces, bloqueios e perfil. Importar adiciona o que falta e pega as configurações do arquivo, a menos que ele seja mais antigo que seu backup mais novo.",
        },
        restoreMessages: {
          q: "Se você restaurar com suas palavras, as mensagens voltam",
          a: "As palavras restauram sua conta, não suas conversas. As mensagens só voltam se outro dispositivo, um amigo que compartilha o histórico ou um membro do Space ainda as tiver; um arquivo de backup não contém nenhuma.",
        },
        backupSize: {
          q: "Se você quiser saber o tamanho de um backup",
          a: "Um arquivo de backup tem no máximo 16 MiB. Ele contém amigos, Spaces, bloqueios, perfil e configurações, nunca mensagens ou anexos, e é preenchido para que o tamanho não revele quantos você tem.",
        },
        buddyMutual: {
          q: "Se um amigo quiser guardar seu backup",
          a: "Vocês precisam confiar um no outro: confiança de um lado só troca declarações, e nenhum arquivo se move. Quando verificado, seu amigo prova que tem a cópia exata.",
        },
        revealWords: {
          q: "Se você mostrar suas palavras de recuperação",
          a: "O Yappers pede a senha do app, ou a confirmação do próprio dispositivo se você não definiu uma. Uma página web ou um compartilhamento de tela não consegue aprovar.",
        },
      },
    },
    people: {
      title: "Amigos e bloqueio",
      entries: {
        block: {
          q: "Se você bloquear alguém",
          a: "A amizade termina, e as solicitações e mensagens dessa pessoa são recusadas. A pessoa não é avisada, e seu histórico de conversa fica.",
        },
        unblock: {
          q: "Se você desbloquear alguém",
          a: "Vocês não voltam a ser amigos. Envie uma nova solicitação se quiser ser.",
        },
        friendLimit: {
          q: "Quantos amigos você pode ter",
          a: "Não há um limite pequeno: o Yappers comporta até 16.384 amigos. Restaurar uma lista muito longa só leva um pouco mais de tempo.",
        },
        requestBudget: {
          q: "Se você enviar muitas solicitações de amizade",
          a: "Uma conta pode enviar cerca de 200 por hora. Uma conta nova começa com menos e ganha mais conforme envelhece. Ninguém tem limite para receber solicitações.",
        },
        requestExpiry: {
          q: "Se uma solicitação de amizade ficar sem resposta",
          a: "Uma solicitação de alguém com quem você não tem conexão expira após 30 dias se ninguém responder. Você pode enviar uma nova a qualquer momento.",
        },
        requestPreparing: {
          q: "Se uma solicitação disser Preparando solicitação",
          a: "Seu dispositivo está fazendo um pequeno trabalho para mostrar que a solicitação não é spam. Pode levar mais tempo quando muitas pessoas estão se cadastrando. Mantenha o diálogo aberto até terminar.",
        },
        groupSize: {
          q: "Quantas pessoas cabem em um grupo",
          a: "Um grupo comporta até 1.000 pessoas. Para uma comunidade maior, use um Space.",
        },
        ignored: {
          q: "Se você ignorar uma solicitação de amizade",
          a: "Ignorar esconde a solicitação e arquiva silenciosamente as novas solicitações dessa pessoa por 7 dias. Você ainda pode aceitá-la na lista Ignorados, ou removê-la para que ela possa pedir de novo.",
        },
        perSender: {
          q: "Se uma pessoa continuar enviando solicitações",
          a: "Sua caixa de correio aceita até 6 solicitações por hora da mesma pessoa, ou 32 pelo seu link de convite; mais do que isso é recusado até a próxima hora. Cada remetente é contado separadamente, então um spammer nunca impede que outras pessoas cheguem até você.",
        },
        strikes: {
          q: "Se você enviar solicitações rápido demais",
          a: "Passar da taxa ou falsificar a verificação de spam adiciona uma advertência. Cada advertência corta pela metade seu limite horário de solicitações pelo resto daquele dia UTC, até chegar a uma; uma solicitação honesta abaixo do nível de trabalho apenas é descartada.",
        },
        friendCode: {
          q: "Se um código de amigo parar de funcionar",
          a: "Um código de amigo curto dura 24 horas e muda todos os dias. Seu código permanente ou QR funciona até você mudá-lo.",
        },
        safetyWords: {
          q: "Se você quiser ter certeza de que um amigo é mesmo ele",
          a: "Abra o perfil dele e escolha Verificar palavras de segurança. Compare as duas linhas de seis palavras pessoalmente ou em uma chamada. Se coincidirem, ninguém trocou a chave da conta; se não, não confie nessa conversa e verifique como você conseguiu o código.",
        },
      },
    },
    spaces: {
      title: "Spaces",
      entries: {
        removed: {
          q: "Se alguém for removido de um Space",
          a: "A pessoa perde o acesso aos canais, e os convites ou links de entrada que ela criou param de funcionar. Um novo convite permite que ela entre de novo.",
        },
        banned: {
          q: "Se alguém for banido",
          a: "A pessoa não pode voltar até ser desbanida, e os convites que ela criou antes param de funcionar.",
        },
        afterRemoval: {
          q: "Logo após uma remoção",
          a: "As novas mensagens ficam bloqueadas para essa pessoa assim que um administrador fica on-line, geralmente em até 10 minutos. Até então, o canal mostra um aviso.",
        },
        joinHistory: {
          q: "Quando você entra em um Space",
          a: "Escolha quanto histórico carregar: 7, 30 ou 90 dias, ou tudo. Alguns Spaces mostram aos novos membros apenas o que é enviado depois que eles entram.",
        },
        joinEdge: {
          q: "Se você vir mensagens de pouco antes de entrar",
          a: "Os relógios dos dispositivos podem diferir um pouco, então uma entrada pode incluir até 5 minutos antes dela.",
        },
        roles: {
          q: "Se faltar uma opção em um Space",
          a: "Seu cargo decide isso. Usar o soundboard, gerenciar sons, gerenciar expressões, instalar apps e espelhar são permissões separadas que um administrador pode dar.",
        },
        mirror: {
          q: "Se você espelhar um Space",
          a: "Este dispositivo mantém o histórico e os arquivos do Space e os compartilha com os membros enquanto o Yappers está em execução.",
        },
        leave: {
          q: "Se você sair de um Space",
          a: "Você perde o acesso aos canais. Só um novo convite permite voltar.",
        },
        memberLimit: {
          q: "Se um Space ficar muito grande",
          a: "Um Space comporta até 5.000 membros, e um grupo até 1.000. Para uma comunidade maior, divida-a em mais de um Space.",
        },
        joinPolicy: {
          q: "Se um link de Space não deixar você entrar",
          a: "Um Space pode ser somente por convite, pedir que um membro aprove cada entrada pelo link, ou deixar qualquer pessoa com o link entrar. Os links também podem expirar, ter limite de usos ou exigir aprovação; peça um novo a um membro.",
        },
        ownership: {
          q: "Se o proprietário passar um Space para outra pessoa",
          a: "O Space só muda quando a pessoa escolhida aceita. Se duas pessoas aceitarem ao mesmo tempo, ele fica sem proprietário até todas, menos uma, desistirem.",
        },
        mirrorLimit: {
          q: "Se você mudar o limite de armazenamento de um espelho",
          a: "Um Space espelhado mantém arquivos de até 25 GB por padrão; você pode definir 1 GB ou mais, ou ilimitado. Um dispositivo pode espelhar até 256 Spaces, e somente enquanto o Yappers está em execução.",
        },
        spaceCap: {
          q: "Se você atingir o limite do diretório de Spaces",
          a: "O diretório de Spaces de uma conta comporta até 1.024 Spaces por vez. Quando ele está cheio, criar outro ou entrar em um é recusado; saia de um Space primeiro. Os Spaces que você não abre há algum tempo dormem em segundo plano e quase não custam nada.",
        },
      },
    },
    apps: {
      title: "Miniapps",
      entries: {
        sealed: {
          q: "O que um miniapp pode acessar",
          a: "Miniapps rodam em uma visão isolada sem acesso à internet. Nunca digite suas palavras de recuperação em um deles.",
        },
        appRoom: {
          q: "O que é uma sala de app",
          a: "Um canal de Space que roda um miniapp para todos nele. Alguém que pode instalar apps o escolhe.",
        },
        appChange: {
          q: "Se o app da sala mudar",
          a: "Atualizar mantém os dados de todos. Substituir começa o app do zero, então o que todos fizeram antes não aparece mais.",
        },
        ledger: {
          q: "Se uma sala for um registro",
          a: "Cada atualização é guardada com quem a enviou e quando. Ninguém pode remover atualizações passadas nem reiniciar o app.",
        },
        appArriving: {
          q: "Se o app de uma sala ainda estiver a caminho",
          a: "Cada dispositivo verifica se o arquivo do app corresponde ao que foi definido, então todos rodam o mesmo app. Ele chega com a sala.",
        },
        live: {
          q: "Sessões ao vivo",
          a: "Sessões ao vivo funcionam em mensagens diretas e salas de app. Você não pode entrar em uma enquanto está em uma chamada, e uma sessão cheia não aceita mais ninguém.",
        },
        removeApp: {
          q: "Se você remover um app de uma conversa",
          a: "O app e o que ele salvou são excluídos somente neste dispositivo. A mensagem fica, e as outras pessoas mantêm a cópia delas.",
        },
        lostAccess: {
          q: "Se alguém for removido ou perder uma permissão",
          a: "A pessoa não pode enviar novas atualizações, mas as passadas ficam, como mensagens. Uma atualização que cruzou a mudança pode ficar nos dispositivos que já a aplicaram. Para limpar uma sala, substitua o app dela.",
        },
        polls: {
          q: "Se você fizer uma enquete",
          a: "Uma enquete tem de 2 a 10 opções, uma pergunta de 300 caracteres e opções de 80 caracteres. Os votos podem ser mudados ou retirados, e cada pessoa tem um voto atual.",
        },
        appSize: {
          q: "Se um miniapp for grande demais",
          a: "Um arquivo de miniapp pode ter até 10 MiB. Os maiores são recusados antes de serem adicionados.",
        },
        asksForWords: {
          q: "Se um miniapp pedir suas palavras de recuperação",
          a: "É um golpe. Um miniapp nunca precisa das suas palavras de recuperação, da sua senha ou dos dados do seu cartão. Feche-o e avise a pessoa que o enviou.",
        },
      },
    },
    media: {
      title: "Chamadas, sons e GIFs",
      entries: {
        soundboard: {
          q: "Limites do soundboard",
          a: "Um Space comporta até 48 sons, cada um com até 5 segundos. Você pode abaixar ou silenciar os sons de uma pessoa.",
        },
        windowShare: {
          q: "Se uma janela compartilhada parecer travada",
          a: "Uma janela coberta ou minimizada atualiza devagar. Mantenha-a visível ou compartilhe a tela inteira.",
        },
        gifs: {
          q: "De onde vêm os GIFs",
          a: "Os GIFs carregam direto do GIPHY, então o GIPHY vê seu endereço IP. No modo privado, o Yappers pergunta antes, e os GIFs que você recebe esperam até você tocá-los.",
        },
        stickers: {
          q: "Por que as figurinhas carregam sozinhas",
          a: "As figurinhas vêm dos seus amigos e Spaces, não de outro serviço, então elas baixam sozinhas.",
        },
        callSize: {
          q: "Se uma chamada ficar muito grande",
          a: "Uma chamada comporta até 75 pessoas. Vídeo e compartilhamento de tela usam a mesma chamada.",
        },
        callRing: {
          q: "Se uma chamada não for atendida",
          a: "Uma chamada direta toca por 30 segundos; o discador de um dispositivo desiste após 15 segundos. Uma chamada pode durar até 24 horas, e o Yappers não grava chamadas.",
        },
      },
    },
    files: {
      title: "Arquivos e fotos",
      entries: {
        receivedFile: {
          q: "Se você receber um arquivo",
          a: "O Yappers verifica o tipo e extensões perigosas, recodifica imagens e verifica arquivos compactados em busca de itens que possam executar ou escapar. Não é um antivírus, então não abra arquivos em que você não confia.",
        },
        photoMetadata: {
          q: "Se você enviar uma foto",
          a: "O Yappers remove localização e outros detalhes ocultos de fotos e, por padrão, de documentos, áudio e vídeo. Se um formato não puder ser limpo, ele avisa e você decide se envia.",
        },
      },
    },
    privacy: {
      title: "Privacidade e contas",
      entries: {
        privateMode: {
          q: "O que o modo privado muda",
          a: "Tudo passa por relays, então as pessoas com quem você conversa não veem seu endereço de rede. Os relays veem, mas nunca suas mensagens. Chamadas e compartilhamentos de tela podem perder qualidade, e prévias e notificações de despertar começam desativadas.",
        },
        accounts: {
          q: "Se você tiver mais de uma conta",
          a: "Uma conta fica aberta por vez; as outras ainda notificam você, e as mensagens delas esperam até 30 dias. Contas com senha do app só recebem notificações push.",
        },
        sharing: {
          q: "Se uma conta que você não está usando continuar compartilhando",
          a: "Com Avisos e compartilhamento, ela mantém os Spaces e arquivos disponíveis para outras pessoas. Ela pausa na bateria ou em redes com limite de dados, e pessoas nos seus Spaces podem ver que essas contas compartilham um dispositivo.",
        },
        inactiveModes: {
          q: "Se você mantiver uma conta sem uso conectada",
          a: "Por padrão, ela roda em segundo plano para mensagens, chamadas e avisos. Avisos e compartilhamento também serve os Spaces e arquivos dela; Desativado deixa apenas notificações push. No celular, só a conta aberta roda.",
        },
        appLock: {
          q: "Se você bloquear o Yappers",
          a: "Com uma senha do app, o Yappers inicia bloqueado e nada se conecta até você desbloquear. Bloqueá-lo depois mantém sincronização, chamadas e transferências em execução, mas as notificações param de mostrar conteúdo.",
        },
      },
    },
    privacyServers: {
      title: "Privacidade e servidores",
      entries: {
        serversSee: {
          q: "Se você quiser saber o que os servidores do Yappers veem",
          a: "Os relays veem conexões, endereços e horários, mas não mensagens ou arquivos. A caixa de correio vê detalhes do envelope, como tamanho e horário, não o que está dentro. O serviço de push vê o token do seu dispositivo e se uma mensagem ou chamada está esperando.",
        },
        standardPrivate: {
          q: "Se você comparar os modos Padrão e Privado",
          a: "O Padrão tenta uma conexão direta, que mostra seu endereço de rede ao outro dispositivo. O Privado evita caminhos públicos e compartilha apenas endereços locais no seu próprio Wi-Fi; todo o resto passa pelos relays em que você confia.",
        },
        publicFallback: {
          q: "Se nossos relays estiverem inacessíveis",
          a: "No modo Padrão, o Yappers espera 45 segundos, verifica os próprios relays e, se nenhum responder, usa relays públicos como último recurso. Ele os deixa assim que um dos seus relays responder. O modo privado nunca os usa.",
        },
        ownRelay: {
          q: "Se você operar seu próprio relay",
          a: "Você pode adicionar até três relays próprios e usá-los em vez dos padrão. Um relay sugerido por um Space só é usado depois que você confia naquele Space.",
        },
      },
    },
    limits: {
      title: "Limites",
      entries: {
        messageLength: {
          q: "Se uma mensagem for muito longa",
          a: "Uma mensagem pode ter até 4.000 caracteres, incluindo legendas e edições. Textos maiores são recusados antes do envio.",
        },
        fileSize: {
          q: "Se um arquivo for muito grande",
          a: "Um arquivo pode ter até 64 GiB. O Yappers o divide em partes criptografadas de 1 MiB e verifica cada parte enquanto baixa.",
        },
        messageRate: {
          q: "Se você enviar mensagens muito rápido",
          a: "Em um canal de Space, uma pessoa pode enviar 5 mensagens novas em 5 segundos. O modo lento pode ser mais restrito.",
        },
      },
    },
    startup: {
      title: "Inicialização e horário",
      entries: {
        startFresh: {
          q: "Se o Yappers não conseguir ler os dados",
          a: "Começar do zero move os dados antigos para outro lugar e nunca os exclui. Você pode trazer de volta o que for legível depois e excluir a pasta antiga quando terminar.",
        },
        newerData: {
          q: "Se uma versão mais nova do Yappers gravou seus dados",
          a: "Atualize o app para abri-los. Começar do zero, em vez disso, move esses dados para outro lugar.",
        },
        clock: {
          q: "Se o relógio do seu dispositivo estiver errado",
          a: "Dispositivos com mais de 5 minutos de diferença não conseguem parear, e outras etapas podem falhar. Ative data e hora automáticas.",
        },
      },
    },
  },
};
