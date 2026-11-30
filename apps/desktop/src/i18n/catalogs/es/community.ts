// es mirror of ../en/community.ts (see that file's own doc).

import type { CommunityError } from "../../../bridge/communityCatalogBridge";
import type { MessageCatalog } from "../../types";

export const communityMessages: MessageCatalog["community"] = {
  relaysTitle: "Retransmisiones de la comunidad",
  relaysDescription: "Retransmisiones que gestionan otras personas. Nunca pueden leer tus mensajes, pero pueden ver tu dirección IP, con quién te conectas y cuándo, y pueden ralentizar o descartar tu tráfico. Nuestras retransmisiones predeterminadas siguen siendo las predeterminadas.",
  mailboxesTitle: "Buzones de la comunidad",
  mailboxesDescription: "Buzones que gestionan otras personas. Nunca pueden leer tus mensajes, pero guardan tu correo sin conexión cifrado, ven cuándo se conectan tus dispositivos y el tamaño de los mensajes, y pueden no entregarlos.",
  useRelay: "Usar esta retransmisión",
  useMailbox: "Usar este buzón",
  inUse: "En uso",
  noLongerListed: "Ya no está en la lista",
  noLongerListedNote: "La lista de la comunidad lo quitó. Sigue seleccionado hasta que lo cambies.",
  refresh: "Actualizar lista",
  refreshing: "Actualizando...",
  updated: (time: string) => `Lista del ${time}`,
  empty: "Aún no hay lista de la comunidad.",
  loadFailed: "No se pudo leer la lista de la comunidad.",
  privacyBlocked: "No disponible en modo privado: la lista viene directamente de GitHub, que vería tu dirección IP, así que el modo privado nunca la descarga. Una lista guardada se sigue mostrando; desactiva el modo privado para actualizarla. Las comprobaciones también están desactivadas.",
  latencyChecking: "Comprobando...",
  latency: (ms: string) => `${ms} ms`,
  latencyDown: "Sin respuesta",
  operator: (name: string) => `Gestionado por ${name}`,
  contact: "Contacto",
  access: { public: "Registro abierto", private: "Solo con invitación" },
  relayLimit: "Hasta tres retransmisiones. Desmarca una primero.",
  saveHint: "Las retransmisiones marcadas se aplican al guardar. Si dejan de responder, las predeterminadas toman el relevo.",
  check: "Comprobar",
  checkAll: "Comprobar todo",
  checksOff: "Una comprobación se conecta directamente al servidor, así que está desactivada en modo privado y en la red local.",
  error: (code: CommunityError): string => {
    switch (code) {
      case "offline":
        return "No se pudo actualizar la lista; se muestra la guardada.";
      case "too_large":
        return "La nueva lista era demasiado grande; se muestra la guardada.";
      case "bad_signature":
        return "La nueva lista no estaba firmada por Yappers; se muestra la guardada.";
      case "invalid":
        return "La nueva lista tenía errores; se muestra la guardada.";
      case "needs_newer_app":
        return "La nueva lista necesita un Yappers más reciente. Actualiza para verla.";
      case "expired":
        return "La nueva lista ha caducado; se muestra la guardada.";
      case "stale":
        return "La nueva lista era más antigua que la guardada; se muestra la guardada.";
    }
  },
};
