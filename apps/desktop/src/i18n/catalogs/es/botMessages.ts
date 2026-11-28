import type { MessageCatalog } from "../../types";

/**
 * Las tarjetas y botones de un bot en un mensaje (docs/design/bot-accounts.md).
 */
export const botMessagesMessages: MessageCatalog["botMessages"] = {
  card: "Tarjeta",
  actions: (bot: string): string => `Acciones de ${bot}`,
  waiting: "Esperando al bot",
  noResponse: (bot: string): string => `${bot} no respondió`,
  failed: {
    unknown_method: (_bot: string): string => "El bot no gestiona esto.",
    invalid_params: (_bot: string): string => "El bot no pudo leer eso.",
    forbidden: (_bot: string): string => "No puedes usar esto aquí.",
    rate_limited: (_bot: string): string => "Ve un poco más despacio e inténtalo de nuevo.",
    host_unavailable: (bot: string): string => `${bot} no está disponible ahora.`,
    timeout: (bot: string): string => `${bot} no respondió`,
    internal: (bot: string): string => `${bot} no pudo procesar eso.`,
  },
  onlyYou: "Solo tú puedes ver esto",
  dismiss: "Descartar",
  choose: "Elegir",
  send: "Enviar",
  pickRange: (min: number, max: number): string => `Elige de ${min} a ${max}`,
  pickOne: "Elige uno",
  openLink: (url: string): string => `Abrir enlace: ${url}`,
  fields: "Detalles",
  cardFailed: "No se pudo mostrar esta tarjeta.",
  thumbnail: "Imagen",
};
