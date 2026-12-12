export const friendSafetyMessages = {
  verify: "Verificar palabras de seguridad",
  title: "Palabras de seguridad",
  tipLabel: "Qué comprueban las palabras de seguridad",
  tip: (name: string) =>
    `Compara ambas filas de seis palabras con ${name}. Si coinciden, nadie cambió la clave de su cuenta.`,
  yourWords: "Tus palabras",
  friendWords: (name: string) => `Palabras de ${name}`,
  intro: (name: string) =>
    `Esta comprobación opcional te ayuda a confirmar que hablas con ${name} en su dispositivo y que nadie intercepta tus mensajes. Comparad ambas filas una vez en persona o por llamada de voz o vídeo. Nunca uséis este chat. Tras confirmar que coinciden, te avisaremos si cambia su clave.`,
  match: "Coinciden, marcar como verificado",
  mismatch: "No coinciden",
  mismatchTitle: "Aún no confíes en este chat",
  mismatchBody:
    "Las palabras no coinciden. Puede que alguien haya cambiado la clave de su cuenta. Comprueba cómo conseguiste su código y quita al amigo si no estás seguro.",
  close: "Cerrar",
  verified: "Verificado",
  verifiedBody: "Estas palabras coincidieron. Puedes comprobarlas de nuevo cuando quieras.",
  removeVerification: "Quitar verificación",
  loading: "Leyendo las palabras de seguridad…",
  loadFailed: "No se pudieron leer las palabras de seguridad.",
  saveFailed: "Ese cambio no se guardó.",
};
