// pt-BR mirror of ../en/community.ts (see that file's own doc).

import type { CommunityError } from "../../../bridge/communityCatalogBridge";
import type { MessageCatalog } from "../../types";

export const communityMessages: MessageCatalog["community"] = {
  relaysTitle: "Relays da comunidade",
  relaysDescription: "Relays mantidos por outras pessoas. Eles nunca leem suas mensagens, mas podem ver seu endereço IP, com quem você se conecta e quando, e podem atrasar ou descartar seu tráfego. Nossos relays padrão continuam sendo o padrão.",
  mailboxesTitle: "Caixas de correio da comunidade",
  mailboxesDescription: "Caixas de correio mantidas por outras pessoas. Elas nunca leem suas mensagens, mas guardam seu correio offline criptografado, veem quando seus dispositivos se conectam e o tamanho das mensagens, e podem falhar na entrega.",
  useRelay: "Usar este relay",
  useMailbox: "Usar esta caixa",
  inUse: "Em uso",
  noLongerListed: "Fora da lista",
  noLongerListedNote: "A lista da comunidade removeu este item. Ele continua selecionado até você mudar.",
  refresh: "Atualizar lista",
  refreshing: "Atualizando...",
  updated: (time: string) => `Lista de ${time}`,
  empty: "Ainda não há lista da comunidade.",
  loadFailed: "Não foi possível ler a lista da comunidade.",
  privacyBlocked: "Indisponível no modo privacidade: a lista vem direto do GitHub, que veria seu endereço IP, então o modo privacidade nunca a baixa. Uma lista salva continua aparecendo; desative o modo privacidade para atualizar. Os testes também ficam desligados.",
  latencyChecking: "Verificando...",
  latency: (ms: string) => `${ms} ms`,
  latencyDown: "Sem resposta",
  operator: (name: string) => `Mantido por ${name}`,
  contact: "Contato",
  access: { public: "Cadastro aberto", private: "Só com convite" },
  relayLimit: "No máximo três relays. Desmarque um primeiro.",
  saveHint: "Os relays marcados valem quando você salvar. Se pararem de responder, os relays padrão assumem.",
  check: "Testar",
  checkAll: "Testar todos",
  checksOff: "Um teste se conecta direto ao servidor, por isso fica desligado no modo privacidade e na rede local.",
  error: (code: CommunityError): string => {
    switch (code) {
      case "offline":
        return "Não foi possível atualizar a lista; a salva aparece.";
      case "too_large":
        return "A nova lista era grande demais; a salva aparece.";
      case "bad_signature":
        return "A nova lista não foi assinada pela Yappers; a salva aparece.";
      case "invalid":
        return "A nova lista estava malformada; a salva aparece.";
      case "needs_newer_app":
        return "A nova lista precisa de um Yappers mais novo. Atualize para vê-la.";
      case "expired":
        return "A nova lista expirou; a salva aparece.";
      case "stale":
        return "A nova lista era mais antiga que a salva; a salva aparece.";
    }
  },
};
