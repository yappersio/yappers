import { commandErrorMessage } from "../../commandErrors";
// The app password and the lock screen (test round 1, T30; Telegram Desktop's local passcode is the
// model): the lock screen and the startup prompt, the lock button, what a refused entry says, the
// call surfaces a locked app still shows, Settings > Privacy's app password group and onboarding's
// optional password step. A password protects this device only, which the words say wherever they
// could be read as the account's.

/** "1 second", "20 seconds"; a wait of a minute or more names both. */
function wait(minutes: number, seconds: number): string {
  const plural = new Intl.PluralRules("pt-BR");
  const minutePart = `${minutes} ${plural.select(minutes) === "one" ? "minuto" : "minutos"}`;
  const secondPart = `${seconds} ${plural.select(seconds) === "one" ? "segundo" : "segundos"}`;
  if (minutes === 0) return secondPart;
  return seconds === 0 ? minutePart : `${minutePart} ${secondPart}`;
}

const STRENGTH = { weak: "Fraca", fair: "Razoável", good: "Boa", strong: "Forte" } as const;

/** The panic and deadhand triggers (test round 1, T44), as a sentence names them. */
const TRIGGER_NAMES = {
  panic: "o atalho de pânico",
  duress: "a senha de coação",
  inactivity: "a exclusão por inatividade",
} as const;

/** "a", "a and b", "a, b and c". */
function nameList(names: readonly string[]): string {
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} e ${names[names.length - 1]}`;
}

export const lockMessages = {
  // The lock screen and the startup prompt.
  lockedTitle: "O Yappers está bloqueado",
  startupTitle: "Bem-vindo de volta",
  backgroundChange: "Mudar fundo da tela de bloqueio",
  unnamedAccount: "Sua conta",
  passwordLabel: "Senha",
  unlock: "Desbloquear",
  // Content-free facts under the identity while the app is locked (#171).
  ambient: {
    active: "O Yappers está ativo",
    mirroring: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? "Espelhando 1 Space" : `Espelhando ${count} Spaces`;
    },
    holdingBackups: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(count) === "one" ? "Guardando o backup de 1 amigo" : `Guardando os backups de ${count} amigos`;
    },
    standardMode: "Conexão padrão",
    privateMode: "Conexão privada",
  },
  capsLock: "O Caps Lock está ativado",
  waitOver: "Você pode tentar de novo agora.",
  unreadableTitle: "Não foi possível verificar o bloqueio do app",
  unreadableLead: "Nada é mostrado até que isso seja possível. Seus dados não mudaram.",

  // What a refused entry or command says; a wrong or backed-off entry adds the wait.
  refusal: (code: string): string => commandErrorMessage("pt-BR", code, "lock.refusal"),
  retryIn: (minutes: number, seconds: number) => `Tente de novo em ${wait(minutes, seconds)}.`,

  // The lock button and its key.
  lockNow: "Bloquear o Yappers",
  lockFailed: "Não foi possível bloquear o Yappers. Tente de novo.",
  // Locking by hand while this device streams (issue #133): the lock ends the stream; a call goes on.
  liveConfirm: {
    title: "Bloquear o Yappers?",
    description: (stream: "screen" | "camera", inCall: boolean): string =>
      `${stream === "camera" ? "Bloquear desliga sua câmera." : "Bloquear encerra sua transmissão."}${
        inCall ? " Sua chamada continua por trás do bloqueio." : ""}`,
    action: "Bloquear",
  },

  // What a locked app still shows of a call: never who is calling, or where.
  incomingCall: "Chamada recebida",
  answerNeedsPassword: "Digite sua senha para atender.",
  accept: "Aceitar",
  decline: "Recusar",
  inCall: "Em chamada",
  mute: "Silenciar",
  unmute: "Ativar microfone",
  hangUp: "Desligar",
  callEnded: "Essa chamada terminou antes de você poder atender.",

  // The password fields shared by Settings and onboarding.
  fields: {
    currentLabel: "Senha atual",
    newLabel: "Nova senha",
    repeatLabel: "Repita a senha",
    showPassword: "Mostrar senha",
    mismatch: "As duas senhas não são iguais.",
    same: "Escolha uma senha diferente da atual.",
    strengthTitle: "Força da senha",
    strengthLabel: (level: "weak" | "fair" | "good" | "strong") =>
      `Força da senha: ${STRENGTH[level]}`,
    strengthHint: (level: "weak" | "fair" | "good" | "strong") => {
      switch (level) {
        case "weak":
          return "Fraca. Use 12 caracteres ou mais; algumas palavras sem relação funcionam bem.";
        case "fair":
          return "Razoável. Adicione outra palavra para ficar mais forte.";
        case "good":
          return "Boa.";
        case "strong":
          return "Forte.";
      }
    },
    forgotTitle: "Não há redefinição",
    forgot:
      "Se esquecer, você precisará das palavras de recuperação. O Yappers não consegue redefini-la.",
    deviceOnly: "Protege somente este dispositivo.",
  },

  // Settings > Privacy > App password.
  settings: {
    groupTitle: "Senha do app",
    groupDescriptionOffMobile: "Pede uma senha quando o Yappers inicia.",
    groupDescriptionOnMobile: "O Yappers pede a senha quando inicia.",
    protectsMobile: "Mantém outras pessoas neste dispositivo fora. Não protege um dispositivo invadido.",
    removeDescriptionMobile: "O Yappers deixa de pedir uma senha.",
    removeConfirmDescriptionMobile: "Qualquer pessoa que use este dispositivo pode abrir o Yappers.",
    idleDescriptionMobile: "Bloqueia após este tempo sem uso, nunca durante uma chamada ou transmissão.",
    groupDescriptionOff:
      "Pede uma senha ao iniciar. Bloqueie a qualquer momento com Ctrl+L.",
    groupDescriptionOn:
      "Pede a senha ao iniciar. Bloqueie a qualquer momento com Ctrl+L.",
    protects:
      "Mantém pessoas no seu computador fora, mas não alguém que assume seu login.",
    setAction: "Definir senha",
    setDone: "Senha definida.",
    changeTitle: "Mudar senha",
    changeAction: "Mudar senha",
    changeDone: "Senha alterada.",
    removeTitle: "Remover senha",
    removeDescription:
      "O Yappers deixa de pedir uma senha.",
    removeAction: "Remover senha",
    removeDone: "Senha removida.",
    removeConfirmTitle: "Remover a senha do app?",
    removeConfirmDescription:
      "Qualquer pessoa que use este computador pode abrir o Yappers.",
    removeConfirmAction: "Remover senha",
    removeConfirmDeadhand: (triggers: readonly ("panic" | "duress" | "inactivity")[]): string =>
      `Também desativa ${nameList(triggers.map((trigger) => TRIGGER_NAMES[trigger]))}, que precisam da senha.`,
    removeChanged: "A senha do app mudou enquanto você decidia. Nada foi removido.",
    staleForm: "A senha do app mudou nesse meio-tempo. Nada foi alterado.",
    lockNowAction: "Bloquear agora",
    idleLabel: "Bloquear automaticamente",
    idleDescription:
      "Depois deste tempo sem usar mouse ou teclado, nunca durante uma chamada ou transmissão.",
    idleOption: (minutes: number): string => {
      if (minutes === 0) return "Nunca";
      if (minutes === 60) return "Depois de 1 hora";
      const plural = new Intl.PluralRules("pt-BR");
      return plural.select(minutes) === "one" ? "Depois de 1 minuto" : `Depois de ${minutes} minutos`;
    },
    idleSaveFailed: "Não foi possível salvar essa escolha. Ela vale até o Yappers reiniciar.",
  },

  // Settings > Privacy > Lock: the three switches and their password check (phone; desktop shows
  // the first only).
  lockGroup: {
    title: "Bloqueio",
    askOnOpen: "Exigir senha para abrir",
    biometric: "Usar impressão digital ou rosto",
    callsRequireUnlock: "Desbloquear para atender chamadas",
    reauthTitle: "Digite a senha do app",
    reauthAction: "Confirmar",
    passwordLabel: "Senha do app",
    needPassword: "Ative “Exigir senha para abrir” primeiro.",
    wrong: "Senha incorreta. Nada foi alterado.",
    throttled: "Muitas tentativas. Tente de novo mais tarde.",
    failed: "Não foi possível mudar isso. Tente de novo.",
    biometricOn: "O desbloqueio por impressão digital está ativado.",
    biometricOff: "O desbloqueio por impressão digital está desativado.",
    biometricCancelled: "Nada foi alterado.",
    biometricChanged: "As impressões digitais mudaram neste celular. Digite a senha do app e ative de novo.",
    biometricLockout: "Muitas tentativas. Digite a senha do app.",
    callsOn: "As chamadas pedem o desbloqueio do celular.",
    callsOff: "As chamadas podem ser atendidas na tela de bloqueio.",
    promptTitle: "Desbloquear o Yappers",
    promptUsePassword: "Usar senha do app",
    unlockWithBiometric: "Usar impressão digital",
  },

  // Onboarding's optional password step (create and import).
  onboarding: {
    title: "Proteja com uma senha",
    lead: "Opcional. O Yappers pede a senha ao iniciar e quando você o bloqueia.",
    laterNote: "Você pode definir, mudar ou remover depois em Configurações > Privacidade.",
    skip: "Pular por enquanto",
    emptyHint: "Digite uma senha ou escolha Pular por enquanto.",
  },
} as const;
