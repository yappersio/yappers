import { commandErrorMessage } from "../../commandErrors";
// The invite dialog (test round 1, wave 3, T41; two tabs since T69): the Friends tab that sends
// each friend their own invite as a message, the view that follows each person's invite, the
// summary it returns with, "Invites you sent", and the Link or code tab with the Space's own code.
// The words for a delivery say only what the app can prove: a message is "queued" once this device
// holds it and "delivered" once a device of theirs confirmed it; anything else is unknown.

import type { InviteSummary } from "../../../features/scopedSpaces/inviteFlow";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";
import type {
  SentInviteDelivery,
  SentInviteState,
} from "../../../features/scopedSpaces/sentInvites";



/** One friend the picker left out when Invite was pressed, and why. */
interface LeftOut {
  name: string;
  reason: "member" | "blocked" | "not_friend";
}

export const inviteFlowMessages = {
  title: "Convidar pessoas",
  sendingTitle: "Enviando convites",
  description: (spaceName: string) => `Traga pessoas para ${spaceName}.`,
  sendingDescription: "Cada pessoa recebe o próprio convite, como uma mensagem.",

  // The two tabs.
  tabs: {
    label: "Formas de convidar",
    friends: "Amigos",
    link: "Link ou código",
  },

  // The Friends tab: one Invite per friend, which turns into that friend's own outcome.
  picker: {
    label: "Amigos para convidar",
    search: "Buscar amigos",
    clearSearch: "Limpar busca",
    noMatch: (query: string) => `Nenhum amigo corresponde a “${query}”.`,
    optionCount: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "amigo" : "amigos"}`;
    },
    hint: "Cada amigo recebe o próprio convite, como uma mensagem.",
    pickedCount: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? "1 pessoa escolhida" : `${count} pessoas escolhidas`;
    },
    inviteSelected: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? "Convidar selecionada" : `Convidar ${count} selecionadas`;
    },
    inviteOne: "Convidar",
    inviteOneLabel: (name: string) => `Convidar ${name}`,
    sendingOne: (name: string) => `Enviando o convite para ${name}…`,
    sentOne: "Enviado",
    sentOneLabel: (name: string) => `Convite enviado para ${name}`,
    checking: "Verificando quem já está neste Space…",
    checkFailed: "Não foi possível verificar quem já está neste Space.",
    checkRetry: "Tentar de novo",
    noFriends: "Você ainda não tem amigos para convidar. Adicione amigos em Pessoas.",
    everyoneIn: "Todos os seus amigos já estão neste Space.",
    otherTab: "Compartilhar um link ou código",
    leftOut: (people: readonly LeftOut[]): string => {
      if (people.length === 1) {
        const { name, reason } = people[0];
        switch (reason) {
          case "member":
            return `${name} já está neste Space, então nenhum convite foi enviado.`;
          case "blocked":
            return `Você bloqueou ${name}, então nenhum convite foi enviado.`;
          case "not_friend":
            return `${name} não é mais seu amigo, então nenhum convite foi enviado.`;
        }
      }
      return `${people.length} pessoas ficaram de fora: entraram neste Space ou não estão mais disponíveis.`;
    },
  },

  // The morphed view: one row per person.
  sending: {
    listLabel: "Progresso do convite",
    statusLabel: (kind: "sending" | "queued" | "delivered" | "failed"): string => {
      switch (kind) {
        case "sending":
          return "Enviando";
        case "queued":
          return "Na fila";
        case "delivered":
          return "Entregue";
        case "failed":
          return "Não enviado";
      }
    },
    statusDetail: (kind: "sending" | "queued" | "delivered"): string => {
      switch (kind) {
        case "sending":
          return "Enviando o convite…";
        case "queued":
          return "Ele chega quando a pessoa ficar on-line.";
        case "delivered":
          return "A pessoa recebeu o convite.";
      }
    },
    retry: "Tentar de novo",
    retryLabel: (name: string) => `Tentar de novo o convite para ${name}`,
    retryAll: "Tentar de novo os que falharam",
    back: "Voltar",
    progress: (done: number, total: number) => `${done} de ${total} concluídos`,
    failure: (code: string): string => commandErrorMessage("pt-BR", code, "inviteFlow.failure"),
  },

  // What the picker says when a run ends, and the toast when it ended with the dialog closed.
  summary: (summary: InviteSummary): string => {
    const plural = new Intl.PluralRules("pt-BR");
    const sent = summary.delivered + summary.queued;
    if (summary.failed > 0) {
      return `${sent} de ${summary.total} convites enviados, ${summary.failed} falharam. Toque em Convidar para tentar de novo.`;
    }
    if (summary.queued === 0) {
      return plural.select(summary.total) === "one" ? "Convite entregue." : `${summary.total} convites entregues.`;
    }
    if (summary.delivered === 0) {
      return plural.select(summary.total) === "one"
        ? "Convite enviado. Ele chega quando a pessoa ficar on-line."
        : `${summary.total} convites enviados. Eles chegam quando as pessoas ficarem on-line.`;
    }
    return `${summary.total} convites enviados: ${summary.delivered} entregues, ${summary.queued} a caminho.`;
  },
  dismissSummary: "Dispensar",
  toastTitle: (failed: number): string => (failed > 0 ? "Alguns convites não saíram" : "Convites enviados"),

  // The Link or code tab: the Space's own code.
  share: {
    policyLoading: "Verificando quem este Space deixa entrar…",
    preparing: "Criando um código de convite…",
    retry: "Tentar de novo",
    works: (remaining: Remaining, until: string): string => {
      if (remaining.unit === "expired") return "Este código expirou.";
      const plural = new Intl.PluralRules("pt-BR");
      const one = plural.select(remaining.count) === "one";
      switch (remaining.unit) {
        case "minutes":
          return `Funciona por mais ${remaining.count} ${one ? "minuto" : "minutos"} (até ${until}).`;
        case "hours":
          return `Funciona por mais ${remaining.count} ${one ? "hora" : "horas"} (até ${until}).`;
        case "days":
          return `Funciona por mais ${remaining.count} ${one ? "dia" : "dias"} (até ${until}).`;
      }
    },
    worksUntilRevoked: "Funciona até você revogar.",
    thisSpace: "este Space",
    uses: (policy: "open" | "approval"): string =>
      policy === "open"
        ? "Qualquer pessoa com o código entra na hora."
        : "Qualquer pessoa com o código pode pedir para entrar.",
    copyText: "Copiar texto do convite",
    copied: "Copiado",
    copyFailed: "Não foi possível copiar para a área de transferência.",
    copiedWithoutLink: "Copiado, mas sem o link completo.",
    invitation: (spaceName: string, code: string, joinLabel: string, link: string | null): string =>
      [
        `Entre no ${spaceName} no Yappers!`,
        `Abra o Yappers, escolha “${joinLabel}” e cole este código: ${code}`,
        ...(link === null ? [] : ["Prefere um link? Cole isto no mesmo lugar:", link]),
      ].join("\n"),
    showLink: "Link completo",
    hideLink: "Ocultar link completo",
    linkLabel: "Link completo",
    linkPreparing: "Criando o link…",
    qr: (code: string) => `QR de ${code}`,
    revoke: "Revogar código",
    revokeTitle: "Revogar este código de convite?",
    revokeDetail: "Ele deixa de permitir que alguém entre. Você pode criar um novo.",
    revokeConfirm: "Revogar código",
    revoked: "Código revogado.",
    newCode: "Novo código",
    expiredNotice: "Este código expirou.",
    shortCodeLabel: "Código curto",
    lookupCodeLabel: "Código YAPPERS",
    shareLinkLabel: "Link",
    lifetimeLabel: "O código curto vale por",
    lifetime: (lifetime: "day" | "week" | "month" | "never"): string => {
      switch (lifetime) {
        case "day":
          return "1 dia";
        case "week":
          return "7 dias";
        case "month":
          return "30 dias";
        case "never":
          return "Nunca expira";
      }
    },
    neverWarning: "Um código que nunca expira pode ser adivinhado ou espalhado com o tempo.",
    neverTipLabel: "Por que um código sem validade é mais arriscado",
    neverTip: "Um código que nunca expira pode ser adivinhado ou espalhado com o tempo, o que pode trazer pedidos de entrada indesejados. Você pode renová-lo quando quiser, e ativar a aprovação de entrada mantém estranhos de fora.",
    approvalHint: "Ative a aprovação de entrada nas configurações do Space para manter estranhos de fora.",
    rotate: "Renovar código",
    rotateTitle: "Renovar o código curto?",
    rotateDetail: "Você recebe um novo código curto e o antigo para de funcionar para novas consultas. Quem já o usou só perde o acesso se você revogar o código (Revogar código). O código YAPPERS e o link completo continuam funcionando.",
    rotateConfirm: "Renovar código",
    lifetimeTitle: "Mudar quanto tempo o código curto vale?",
    lifetimeDetail: "Isso cria um novo código curto e o atual para de funcionar. O código YAPPERS e o link completo continuam funcionando.",
    lifetimeConfirm: "Criar código novo",
    shortEnded: "O código curto expirou. O código YAPPERS e o link continuam funcionando.",
    newShortCode: "Novo código curto",
  },

  // Invites you sent, under the Friends tab.
  sent: {
    heading: "Convites que você enviou",
    loading: "Lendo os convites que você enviou…",
    none: "Nenhum convite enviado para este Space ainda.",
    unavailable: "Não é possível ler seus convites agora.",
    partial: "Alguns convites não puderam ser lidos e podem estar faltando.",
    partialMore: "Mostrando os convites lidos até agora. Outros mais antigos podem vir depois.",
    more: "Procurar mais",
    someone: "Alguém",
    state: (state: SentInviteState): string => {
      switch (state) {
        case "available":
          return "Ainda não usado.";
        case "used":
          return "Usado para entrar.";
        case "revoked":
          return "Revogado.";
        case "expired":
          return "Expirado.";
        case "unusable":
          return "Não pode mais ser usado.";
        case "held":
          return "Sem efeito aqui.";
        case "unknown":
          return "Ainda não verificado.";
      }
    },
    delivery: (delivery: SentInviteDelivery): string => {
      switch (delivery) {
        case "sending":
          return "Mensagem sendo enviada…";
        case "queued":
          return "Mensagem na fila neste dispositivo.";
        case "delivered":
          return "Mensagem entregue.";
        case "failed":
          return "Mensagem não enviada.";
        case "unknown":
          return "Entrega desconhecida.";
      }
    },
    copy: "Copiar código",
    copyLabel: (name: string) => `Copiar o código de ${name}`,
    copyLabelSomeone: "Copiar o código de uma pessoa",
    codeInvitation: (spaceName: string, code: string, joinLabel: string): string =>
      [
        `Entre no ${spaceName} no Yappers! Este código foi feito só para você.`,
        `Abra o Yappers, escolha “${joinLabel}” e digite: ${code}`,
      ].join("\n"),
    revoke: "Revogar",
    revokeLabel: (name: string) => `Revogar o convite de ${name}`,
    revokeLabelSomeone: "Revogar este convite",
    revokeTitle: (name: string) => `Revogar o convite de ${name}?`,
    revokeTitleSomeone: "Revogar este convite?",
    revokeDetail:
      "O convite e os códigos dele param de funcionar.",
    revokeConfirm: "Revogar convite",
  },
} as const;
