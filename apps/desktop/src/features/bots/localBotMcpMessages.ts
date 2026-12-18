import type { Locale } from "../../i18n/locale";

// Local bot MCP strings live with the feature.
export const localBotMcpMessages = {
  en: {
    postYapps: "Where the agent may post Yapps.",
    libraryAccess: "Let this agent list and post your saved Yapps and ask to save new ones.",
    stopFailed: (bots: string) => `Could not finish turning off AI for ${bots}. Try again.`,
  },
  tr: {
    postYapps: "Ajanın Yapp paylaşabileceği yerler.",
    libraryAccess: "Bu ajan kayıtlı Yapp’larını listeleyip paylaşabilir ve yenilerini kaydetmek için izin isteyebilir.",
    stopFailed: (bots: string) => `Şu botlarda yapay zekâ tamamen kapatılamadı: ${bots}. Tekrar deneyin.`,
  },
  de: {
    postYapps: "Wo der Agent Yapps posten darf.",
    libraryAccess: "Dieser Agent darf deine gespeicherten Yapps auflisten und posten sowie um Erlaubnis bitten, neue zu speichern.",
    stopFailed: (bots: string) => `Die KI konnte für folgende Bots nicht vollständig ausgeschaltet werden: ${bots}. Versuche es erneut.`,
  },
  es: {
    postYapps: "Dónde puede publicar Yapps el agente.",
    libraryAccess: "Este agente puede listar y publicar tus Yapps guardadas y pedir permiso para guardar otras nuevas.",
    stopFailed: (bots: string) => `No se pudo terminar de desactivar la IA de estos bots: ${bots}. Inténtalo de nuevo.`,
  },
  fr: {
    postYapps: "Où l’agent peut publier des Yapps.",
    libraryAccess: "Cet agent peut lister et publier vos Yapps enregistrées et demander à en enregistrer de nouvelles.",
    stopFailed: (bots: string) => `Impossible de terminer la désactivation de l’IA pour les bots suivants : ${bots}. Réessayez.`,
  },
  "pt-BR": {
    postYapps: "Onde o agente pode publicar Yapps.",
    libraryAccess: "Este agente pode listar e publicar seus Yapps salvos e pedir permissão para salvar novos.",
    stopFailed: (bots: string) => `Não foi possível terminar de desativar a IA destes bots: ${bots}. Tente novamente.`,
  },
} satisfies Record<Locale, {
  postYapps: string;
  libraryAccess: string;
  stopFailed(bots: string): string;
}>;
