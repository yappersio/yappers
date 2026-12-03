import { commandErrorMessage } from "../../commandErrors";
// Catalog for the settings page's mailbox section (plan slice M07i, owner
// decision 58): which mailbox the account's HubCard names, what is in use
// now and why it differs from the choice, the refusals a change meets, and
// the test of a pasted route (test round 1, T39).

import type {
  MailboxTestError,
} from "../../../bridge/mailboxSettingsBridge";
import type { MailboxRouteTextError } from "../../../features/settings/mailboxSettingsModel";

export const mailboxMessages = {
  setupStatus: "Configuração",
  setUp: "Configurar",
  deliveryHealth: "Entrega off-line",
  health: {
    unknown: "Ainda não verificada",
    healthy: "Disponível",
    degraded: "A entrega pode demorar mais",
    unavailable: "Indisponível agora",
  },
  signup: {
    label: "Configurando sua caixa de correio",
    progress: "Configurando sua caixa de correio… A primeira conexão pode demorar um pouco mais enquanto seu dispositivo faz uma pequena verificação de segurança.",
    busy: "A caixa de correio está ocupada; isso pode levar um minuto.",
  },
  section: "Caixa de correio",
  title: "Caixa de correio",
  description:
    "Guarda mensagens enquanto o Yappers está fechado.",
  choicesLabel: "Escolha sua caixa de correio",
  operator: "Caixa de correio do Yappers",
  recommended: "Recomendada",
  custom: "Uma caixa de correio personalizada",
  routeLabel: "Configuração da caixa de correio (JSON)",
  routeError: (error: MailboxRouteTextError): string => {
    switch (error) {
      case "empty":
        return "Cole a rota da caixa de correio primeiro.";
      case "too_large":
        return "Esta rota é grande demais para ser uma rota de caixa de correio.";
      case "not_json":
        return "Isto não é JSON válido. Cole a rota exatamente como você a recebeu.";
      case "shape":
        return "Isto não é uma rota de caixa de correio. Cole o arquivo como você o recebeu.";
    }
  },
  test: "Testar",
  testing: "Testando...",
  answered: (time: string) => `A caixa de correio respondeu em ${time} ms.`,
  testFailed: (error: MailboxTestError, code?: string): string => commandErrorMessage("pt-BR", code ?? "mailbox_test_" + error, "mailbox.testFailed"),
  checking: "Aplicando a configuração da caixa de correio...",
  apply: "Aplicar",
  applied: "Configurações da caixa de correio aplicadas.",
  notSetUp: "Ainda não configurada",
  setupPending: "A configuração da caixa de correio não foi concluída. Mantenha o app on-line para tentar de novo.",
  loadError: "Não foi possível carregar as configurações da caixa de correio.",
  refusal: (code: string, graceEnds: string | null): string => commandErrorMessage("pt-BR", code, "mailbox.refusal", graceEnds),
  switch: {
    advanced: "Avançado",
    change: "Mudar caixa de correio",
    account: "ID da sua conta",
    copy: "Copiar ID da conta",
    copied: "ID da conta copiado",
    choices: "Usar",
    operator: "Caixas de correio do Yappers",
    custom: "Meu servidor",
    mixed: "Meu servidor + uma caixa de correio do Yappers",
    recommend: "Recomendado para um servidor doméstico. Você escolhe.",
    main: "Abra isto no seu dispositivo principal para mudar sua caixa de correio.",
    route: "Cole o link do servidor ou a configuração da caixa de correio",
    check: "Verificar caixa de correio",
    checking: "Verificando…",
    review: "Revisar mudança",
    probe: "A verificação pode criar uma alocação e um teste criptografado temporário. Ela não notifica amigos.",
    labels: ["Identidade do servidor", "Resposta do servidor", "Conta permitida", "Conta aceita", "Teste salvo", "Teste relido"],
    passed: "Aprovado",
    failed: "Falhou",
    pending: "Não verificado",
    checked: "Verificado",
    invalid: "Cole o link ou a configuração de um servidor.",
    summary: "Seus amigos serão avisados para deixar novas mensagens na sua nova caixa de correio. As notificações do seu celular virão por ela. Uma caixa de correio errada ou instável pode impedir que mensagens cheguem até você. Se sua única caixa de correio estiver fora do ar, as mensagens dos amigos esperam até ela voltar ou até vocês dois estarem on-line.",
    phrase: "Eu sei o que estou fazendo",
    prompt: "Digite a frase para confirmar esta mudança.",
    confirm: "Confirmar mudança de caixa de correio",
    requested: "Mudança solicitada. Dispositivos off-line continuam pendentes.",
    error: "A mudança não pôde continuar. Verifique a caixa de correio de novo.",
    devicesPending: "dispositivos pendentes. Abra o Yappers neles para continuar.",
    reasons: {
      account_not_allowed: "Esta caixa de correio não permite sua conta. Adicione o ID da sua conta à lista de permissões e verifique de novo.",
      full: "A caixa de correio está cheia.",
      identity: "A chave do servidor não corresponde a esta configuração.",
      check_failed: "A verificação da caixa de correio falhou.",
      check_too_soon: "Aguarde um minuto antes de verificar esta caixa de correio de novo.",
    },
    failures: ["A chave do servidor não corresponde a esta configuração.", "A caixa de correio não respondeu.", "Esta caixa de correio não permite sua conta.", "O servidor recusou uma alocação para sua conta.", "A caixa de correio não salvou o teste.", "Não foi possível ler de volta o teste salvo."],
  },
} as const;
