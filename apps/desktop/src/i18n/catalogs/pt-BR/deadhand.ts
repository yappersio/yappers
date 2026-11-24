import { commandErrorMessage } from "../../commandErrors";
// Panic and deadhand (test round 1, T44; Briar's panic button, GrapheneOS's duress PIN and Telegram's
// "delete my account if away for" are the models): Settings > Privacy's group, the dialog that turns a
// trigger on, changes it or turns it off (with its recovery-words check), the confirmations, and the
// panic prompt. A wipe erases this device only, which the words say wherever they could be read as the
// account's; they never claim a guarantee the app cannot keep (other people's copies, a solid-state
// drive's leftovers, the account's other devices).

export type DeadhandTriggerName = "panic" | "duress" | "inactivity";
export type DeadhandModeName = "on" | "change" | "off";

const TRIGGER_NAMES = {
  panic: "o atalho de pânico",
  duress: "a senha de coação",
  inactivity: "a exclusão por inatividade",
} as const;

/** "3 days", "1 day". */
function days(count: number): string {
  const plural = new Intl.PluralRules("pt-BR");
  return `${count} ${plural.select(count) === "one" ? "dia" : "dias"}`;
}

export const deadhandMessages = {
  // Settings > Privacy > Panic and deadhand.
  settings: {
    groupTitle: "Pânico e exclusão automática",
    groupDescription:
      "Apagar rapidamente os dados do Yappers neste dispositivo: por atalho, segunda senha ou tempo ausente.",
    // Phones have no system-wide shortcut, so their description leaves the panic shortcut out (#30).
    mobileGroupDescription:
      "Apagar os dados do Yappers neste dispositivo: por segunda senha ou tempo ausente.",
    unreadableTitle: "Não foi possível ler estas configurações",
    unreadable: "Nada foi alterado. Tente de novo em um instante.",
    needsPasswordTitle: "Defina uma senha do app primeiro",
    needsPassword:
      "Estes recursos precisam de uma senha do app. Removê-la os desativa.",
    // A trigger switch tapped without an app password says why, as a toast titled with the
    // trigger's group title that offers Set app password.
    needsPasswordFor: {
      panic: "Defina uma senha do app primeiro. O atalho de pânico só funciona com uma.",
      duress: "Defina uma senha do app primeiro. A senha de coação só funciona com uma.",
      inactivity: "Defina uma senha do app primeiro. A exclusão por tempo ausente só funciona com uma.",
    },
    setPassword: "Definir senha do app",
    wipeTitle: "Uma exclusão não pode ser desfeita",
    wipe: "Exclui todos os dados do Yappers neste dispositivo. Outras pessoas mantêm as cópias delas, e seus outros dispositivos não são avisados. Só as suas palavras de recuperação ou outro dispositivo restauram.",
    diskNote:
      "Não é criptografado no disco, então um SSD pode manter vestígios dos dados excluídos.",

    panicTitle: "Atalho de pânico",
    panicDescription:
      "Pressione um atalho em qualquer lugar e depois a senha do app: os dados do Yappers neste dispositivo são excluídos.",
    shortcutLabel: "Atalho",
    shortcutChange: "Mudar atalho",
    shortcutWorks: "Funciona em todos os apps.",
    shortcutUnavailable:
      "Este atalho não está funcionando; outro app pode usá-lo. Escolha outro.",
    shortcutStarting: "Preparando o atalho…",

    duressTitle: "Senha de coação",
    duressDescription:
      "Uma segunda senha. Digitada no desbloqueio, ela exclui silenciosamente os dados do Yappers neste dispositivo.",
    duressIsSet: "Definida",
    duressHidden: "O Yappers não a mostra de novo.",
    duressChange: "Mudar senha",

    inactivityTitle: "Excluir após tempo ausente",
    inactivityDescription:
      "Se o Yappers não for desbloqueado por este período, os dados dele neste dispositivo são excluídos.",
    inactivityLabel: "Excluir após",
    inactivityChange: "Mudar período",
    inactivityOption: (count: number): string => days(count),
    inactivityDue: (when: string): string =>
      `Os dados do Yappers neste dispositivo são excluídos em ${when}, a menos que você desbloqueie antes.`,
    inactivityClock:
      "Conta a partir do seu último desbloqueio. Voltar o relógio pode burlar isso.",

    done: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      const name = TRIGGER_NAMES[trigger];
      switch (mode) {
        case "on":
          return `Ativado: ${name}.`;
        case "change":
          return `Alterado: ${name}.`;
        case "off":
          return `Desativado: ${name}.`;
      }
    },
  },

  // The dialog behind each switch and Change button.
  dialog: {
    title: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      switch (mode) {
        case "on":
          return trigger === "panic"
            ? "Ativar o atalho de pânico"
            : trigger === "duress"
              ? "Ativar a senha de coação"
              : "Ativar a exclusão por inatividade";
        case "change":
          return trigger === "panic"
            ? "Mudar o atalho de pânico"
            : trigger === "duress"
              ? "Mudar a senha de coação"
              : "Mudar o período de inatividade";
        case "off":
          return trigger === "panic"
            ? "Desativar o atalho de pânico"
            : trigger === "duress"
              ? "Desativar a senha de coação"
              : "Desativar a exclusão por inatividade";
      }
    },
    lead: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "O Yappers esquece a senha de coação. Digitá-la passará a contar como senha incorreta."
          : `O Yappers deixa de usar ${TRIGGER_NAMES[trigger]}. Nada neste dispositivo é excluído.`;
      }
      switch (trigger) {
        case "panic":
          return "Escolha as teclas que abrem o aviso de exclusão.";
        case "duress":
          return "Escolha uma segunda senha que exclui silenciosamente os dados do Yappers neste dispositivo.";
        case "inactivity":
          return "Escolha por quanto tempo o Yappers pode ficar sem ser aberto antes que os dados dele neste dispositivo sejam excluídos.";
      }
    },
    submit: (mode: DeadhandModeName): string => {
      switch (mode) {
        case "on":
          return "Ativar";
        case "change":
          return "Salvar";
        case "off":
          return "Desativar";
      }
    },
    appPasswordLabel: "Senha do app",
    appPasswordHint: "Confirma esta mudança.",
    duressLabel: "Senha de coação",
    duressRepeatLabel: "Repita a senha de coação",
    showPassword: "Mostrar senha",
    periodLabel: "Excluir após",
    shortcutLabel: "Atalho",
    shortcutHint: "Inclua Ctrl, Alt ou Win para que a digitação não o acione.",
    shortcutNeedsModifier: "Adicione Ctrl, Alt ou Win a essa tecla.",
    shortcutRecord: "Escolher um atalho",
    shortcutRecording: "Pressione as teclas… (Esc cancela)",
    proofTitle: "Confirme suas palavras de recuperação",
    proofWordsLead:
      "Você precisará destas palavras depois de uma exclusão. Digite as palavras pedidas.",
    proofWord: (position: number): string => `Palavra ${position}`,
    showWord: "Mostrar palavra",
    proofUseDevice: "Usar outro dispositivo",
    proofUseWords: "Usar palavras de recuperação",
    proofDeviceLead:
      "Você precisará de outro dispositivo para restaurar. Vamos verificar se há um.",
    proofNoWordsLead:
      "Suas palavras de recuperação não estão neste dispositivo, então você precisará de outro dispositivo para restaurar.",
  },

  // The shared confirmation before a trigger is armed or cleared.
  confirm: {
    title: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      const name = TRIGGER_NAMES[trigger];
      return mode === "on" ? `Ativar ${name}?` : `Desativar ${name}?`;
    },
    description: (trigger: DeadhandTriggerName, mode: DeadhandModeName): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Digitá-la contará como senha incorreta."
          : "Nada neste dispositivo é excluído.";
      }
      switch (trigger) {
        case "panic":
          return "O atalho mais a senha do app excluem os dados do Yappers neste dispositivo. Isso não pode ser desfeito.";
        case "duress":
          return "Digitá-la no desbloqueio exclui silenciosamente os dados do Yappers neste dispositivo. Isso não pode ser desfeito.";
        case "inactivity":
          return "Os dados do Yappers neste dispositivo são excluídos se ele não for desbloqueado a tempo. Isso não pode ser desfeito.";
      }
    },
    action: (mode: DeadhandModeName): string => (mode === "on" ? "Ativar" : "Desativar"),
    changed: "Estas configurações mudaram enquanto você decidia. Nada foi alterado.",
  },

  // The panic prompt, in the look's own card.
  panic: {
    title: "Excluir os dados do Yappers neste dispositivo?",
    lead: "Tudo que o Yappers guarda aqui é excluído. Isso não pode ser desfeito.",
    passwordLabel: "Senha do app",
    wipe: "Excluir dados",
    cancel: "Cancelar",
    wiping: "Excluindo os dados do Yappers neste dispositivo. O Yappers reinicia em um instante.",
    turnedOff: "O atalho de pânico foi desativado. Nada foi excluído.",
    shortcutFailed: (keys: string): string =>
      `O Yappers não conseguiu assumir o atalho de pânico ${keys}. Outro app pode estar usando.`,
  },

  // What a form's own check says before anything is sent.
  problem: (problem: string): string => {
    switch (problem) {
      case "password_empty":
        return "Digite a senha do app.";
      case "password_too_long":
        return "Longa demais. Use no máximo cerca de 1.000 caracteres.";
      case "duress_empty":
        return "Digite a senha de coação.";
      case "duress_too_long":
        return "Longa demais. Use no máximo cerca de 1.000 caracteres.";
      case "duress_mismatch":
        return "As duas senhas de coação não são iguais.";
      case "shortcut_missing":
        return "Escolha um atalho primeiro.";
      case "shortcut_unchanged":
        return "Esse já é o atalho de pânico.";
      case "shortcut_voice":
        return "O falar ao apertar já usa esta combinação de teclas. Escolha outra.";
      case "shortcut_unavailable":
        return "Esse atalho não está disponível. Escolha outro.";
      case "period_unchanged":
        return "Esse já é o período.";
      case "proof_incomplete":
        return "Digite as três palavras.";
      case "locked":
        return "O Yappers está bloqueado. Desbloqueie-o e tente de novo.";
      case "stale":
        return "Estas configurações mudaram nesse meio-tempo. Nada foi alterado.";
      default:
        return "O Yappers não conseguiu fazer isso. Nada foi alterado.";
    }
  },

  // The refusals of the deadhand commands (the app password's own are in `lock.refusal`).
  refusal: (code: string): string => commandErrorMessage("pt-BR", code, "deadhand.refusal"),
} as const;
