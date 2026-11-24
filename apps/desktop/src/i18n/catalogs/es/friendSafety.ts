export const friendSafetyMessages = {
  verify: "Verificar palabras de seguridad",
  title: "Palabras de seguridad",
  tipLabel: "Qué comprueban las palabras de seguridad",
  tip: (name: string) =>
    `Compara ambas filas de seis palabras con ${name}. Si coinciden, nadie cambió la clave de su cuenta.`,
  yourWords: "Tus palabras",
  friendWords: (name: string) => `Palabras de ${name}`,
  intro: (name: string) =>
    `Compara ambas filas con ${name} en persona o en una llamada. Si coinciden, no hay nadie en medio.`,
  match: "Coinciden — marcar como verificado",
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
