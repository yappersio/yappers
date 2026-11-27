// Regras de AutoMod de um Space (2026-11-27): filtro de links, limite de menções e limites de spam
// ao lado do filtro de palavras. O app de cada membro aplica a mesma regra assinada; um app
// modificado ainda pode ler o que está retido.

export const autoModMessages = {
  section: {
    title: "AutoMod",
    lead: "Retenha ou bloqueie links, menções em massa e spam.",
    honesty: "O AutoMod roda no dispositivo de cada membro. Um app modificado ainda pode ler o que está retido.",
    loading: "Carregando o AutoMod",
    loadFailedTitle: "Não foi possível carregar o AutoMod",
    noPermission: "Mudar o AutoMod exige a permissão Moderar mensagens.",

    linkTitle: "Links",
    linkLead: "Escolha quais links uma mensagem pode levar.",
    linkModeLabel: "Regra de links",
    modes: {
      off: "Desligada",
      blockAll: "Bloquear todos os links",
      allow: "Permitir só os domínios listados",
      block: "Bloquear os domínios listados",
    },
    linkActionLabel: "Quando um link quebra a regra",
    actions: {
      hold: "Reter para revisão",
      block: "Bloquear",
    },
    domainsLabel: "Domínios permitidos ou bloqueados",
    domainsHint: "example.com também cobre seus subdomínios. No máximo 200.",
    domainsPlaceholder: "example.com",
    addDomain: "Adicionar domínio",
    removeDomain: (domain: string): string => `Remover ${domain}`,
    noDomains: "Nenhum domínio listado.",
    domainProblem: "Digite um domínio, não um link com caminho.",
    linkExemptRoleLabel: "Isenção de links",
    linkExemptRoleHint: "Membros deste cargo podem postar links livremente.",
    noRole: "Nenhum cargo",

    mentionTitle: "Menções",
    mentionLead: "Limite quantas pessoas ou cargos uma mensagem nomeia.",
    mentionLimitLabel: "Máximo de menções",
    mentionLimitHint: "0 desliga a regra. Passar do limite exige Moderar mensagens.",
    mentionLimitUnit: "menções",

    repeatTitle: "Texto repetido",
    repeatLead: "Retenha o mesmo texto postado de novo e de novo.",
    repeatCountLabel: "Cópias",
    repeatCountHint: "A terceira cópia e as seguintes esperam revisão.",
    repeatWindowLabel: "Dentro de",
    repeatWindowUnit: "segundos",

    rateTitle: "Ritmo de mensagens",
    rateLead: "Retenha as mensagens de um membro acima do ritmo.",
    rateCountLabel: "Mensagens por 10 segundos",
    rateCountHint: "As mensagens acima disso esperam revisão.",

    exemptTitle: "Isenções",
    exemptLead: "O dono e os Admins são sempre isentos. Adicione cargos aqui.",
    exemptRolesLabel: "Cargos isentos",
    exemptRolesHint: "Até oito cargos.",
    noExemptRoles: "Nenhum cargo extra.",

    save: "Salvar o AutoMod",
    revert: "Desfazer mudanças",
    saved: "AutoMod salvo.",
    nothingChanged: "Nada mudou.",
    saveFailed: "Não foi possível salvar o AutoMod.",
    changedElsewhereTitle: "AutoMod mudou em outro lugar",
    changedElsewhere: "Outro moderador salvou mudanças. Recarregue para vê-las; as suas serão perdidas.",
    reload: "Recarregar",
    limits: (domains: number, max: number, roles: number, maxRoles: number): string =>
      `${domains} de ${max} domínios. ${roles} de ${maxRoles} cargos isentos.`,
  },
} as const;
