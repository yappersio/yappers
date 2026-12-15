import type { AccountBackupStatus, BackupBuddyStatus, BackupTrustChange } from "../settings/accountStateExport";
import type { Locale } from "../../i18n/locale";

// The native bridge validates the first page. Validate the additive fields and
// every continuation before using any of them to claim protection.
export function backupStatusDetails(status: AccountBackupStatus | null) {
  const buddies: BackupBuddyStatus[] = [];
  let unsigned = 0, unconfirmed = 0;
  const invalid = () => ({ buddies: [] as BackupBuddyStatus[], unsigned: 0, unconfirmed: 0,
    importUnavailable: true, unavailable: true });
  const extra = status as (AccountBackupStatus & { importUnavailable?: unknown; buddyPages?: unknown }) | null;
  if (extra?.importUnavailable !== undefined && typeof extra.importUnavailable !== "boolean") return invalid();
  const pages: unknown = extra?.buddyPages === undefined ? [] : extra.buddyPages;
  if (!Array.isArray(pages)) return invalid();
  const count = (value: unknown) => value === null || (typeof value === "number" && Number.isSafeInteger(value) && value >= 0);
  for (let i = -1; i < pages.length; i++) {
    const page: unknown = i < 0 ? status?.buddies ?? [] : pages[i];
    if (!Array.isArray(page) || page.length > 65_536) return invalid();
    for (const entry of page as unknown[]) {
      if (typeof entry !== "object" || entry === null) return invalid();
      const row = entry as BackupBuddyStatus & { withdrawn?: unknown };
      if (typeof row.accountId !== "string" || typeof row.trusted !== "boolean" || typeof row.trustsBack !== "boolean"
        || !count(row.verifiedAtMs) || !count(row.holdingBytes)
        || (row.withdrawn !== undefined && typeof row.withdrawn !== "boolean")
        || (row.trusted && row.withdrawn)) return invalid();
      buddies.push(row);
      if (row.trusted) unsigned++;
      if (row.withdrawn) unconfirmed++;
    }
  }
  return { buddies, unsigned, unconfirmed, importUnavailable: extra?.importUnavailable === true, unavailable: false };
}

export const backupMessages = {
  en: {
    importUnavailable: "The pending backup import could not be read. You can still change backup settings.",
    more: "Show more friends",
    off: "Turning off deletes the backups you hold for friends and their verification records on this device. Friends may be offline. Delivery of withdrawal requests and deletion of remote copies cannot be confirmed.",
    unsigned: "Some withdrawal requests still need your signature.",
    unconfirmed: "Withdrawals signed. Delivery and deletion of remote copies are unconfirmed.",
    partial: "Partial backup saved. Some records are missing. Keep your previous backup.",
    partialUnconfirmed: "Some records are missing and the save could not be confirmed. Keep your previous backup.",
  },
  tr: {
    importUnavailable: "Bekleyen yedek içe aktarma işlemi okunamadı. Yedekleme ayarlarını yine de değiştirebilirsin.",
    more: "Daha fazla arkadaş göster",
    off: "Kapatınca bu cihazda arkadaşların için tuttuğun yedekler ve doğrulama kayıtları silinir. Arkadaşların çevrimdışı olabilir. İptal isteklerinin ulaştığı ve uzaktaki kopyaların silindiği doğrulanamaz.",
    unsigned: "Bazı iptal istekleri hâlâ imzanı bekliyor.",
    unconfirmed: "İptal istekleri imzalandı. Teslim edildikleri ve uzaktaki kopyaların silindiği doğrulanmadı.",
    partial: "Kısmi yedek kaydedildi. Bazı kayıtlar eksik. Önceki yedeğini sakla.",
    partialUnconfirmed: "Bazı kayıtlar eksik ve yedeğin kaydedildiği doğrulanamadı. Önceki yedeğini sakla.",
  },
  de: {
    importUnavailable: "Der ausstehende Backup-Import konnte nicht gelesen werden. Du kannst die Backup-Einstellungen weiterhin ändern.",
    more: "Weitere Freunde anzeigen",
    off: "Beim Ausschalten werden die Backups deiner Freunde und die Prüfnachweise auf diesem Gerät gelöscht. Freunde können offline sein. Die Zustellung der Widerrufe und das Löschen entfernter Kopien lassen sich nicht bestätigen.",
    unsigned: "Einige Widerrufe benötigen noch deine Unterschrift.",
    unconfirmed: "Widerrufe signiert. Zustellung und Löschung entfernter Kopien sind unbestätigt.",
    partial: "Unvollständiges Backup gespeichert. Einige Einträge fehlen. Behalte dein vorheriges Backup.",
    partialUnconfirmed: "Einige Einträge fehlen und das Speichern konnte nicht bestätigt werden. Behalte dein vorheriges Backup.",
  },
  es: {
    importUnavailable: "No se pudo leer la importación pendiente. Aún puedes cambiar los ajustes de las copias de seguridad.",
    more: "Mostrar más amigos",
    off: "Al desactivar esta opción se borran las copias de tus amigos y sus registros de verificación en este dispositivo. Puede que tus amigos estén desconectados. No se puede confirmar la entrega de las solicitudes de revocación ni el borrado de las copias remotas.",
    unsigned: "Algunas solicitudes de revocación aún necesitan tu firma.",
    unconfirmed: "Solicitudes firmadas. No se ha confirmado la entrega ni el borrado de las copias remotas.",
    partial: "Se guardó una copia parcial. Faltan algunos registros. Conserva tu copia anterior.",
    partialUnconfirmed: "Faltan algunos registros y no se pudo confirmar el guardado. Conserva tu copia anterior.",
  },
  fr: {
    importUnavailable: "Impossible de lire l’importation en attente. Tu peux toujours modifier les paramètres de sauvegarde.",
    more: "Afficher plus d’amis",
    off: "La désactivation supprime les sauvegardes de tes amis et leurs preuves de vérification sur cet appareil. Tes amis peuvent être hors ligne. La réception des demandes de révocation et la suppression des copies distantes ne peuvent pas être confirmées.",
    unsigned: "Certaines demandes de révocation attendent encore ta signature.",
    unconfirmed: "Demandes signées. La réception et la suppression des copies distantes restent à confirmer.",
    partial: "Sauvegarde partielle enregistrée. Certaines données manquent. Garde ta sauvegarde précédente.",
    partialUnconfirmed: "Certaines données manquent et l’enregistrement n’a pas pu être confirmé. Garde ta sauvegarde précédente.",
  },
  "pt-BR": {
    importUnavailable: "Não foi possível ler a importação pendente. Você ainda pode alterar as configurações de backup.",
    more: "Mostrar mais amigos",
    off: "Ao desativar, os backups dos seus amigos e os registros de verificação serão apagados deste dispositivo. Seus amigos podem estar offline. Não é possível confirmar a entrega dos pedidos de revogação nem a exclusão das cópias remotas.",
    unsigned: "Alguns pedidos de revogação ainda precisam da sua assinatura.",
    unconfirmed: "Pedidos assinados. A entrega e a exclusão das cópias remotas não foram confirmadas.",
    partial: "Backup parcial salvo. Faltam alguns registros. Guarde o backup anterior.",
    partialUnconfirmed: "Faltam alguns registros e não foi possível confirmar que o backup foi salvo. Guarde o backup anterior.",
  },
} satisfies Record<Locale, Record<"off" | "unsigned" | "unconfirmed" | "partial" | "partialUnconfirmed" | "importUnavailable" | "more", string>>;

export function partialSaveWarning(code: string, locale: Locale): string | null {
  if (code === "account_export_partial_saved") return backupMessages[locale].partial;
  if (code === "account_export_partial_unconfirmed") return backupMessages[locale].partialUnconfirmed;
  return null;
}

/** The honest notice a trust change earns when it was a no-op or a stale refusal. */
export type BackupTrustNotice = "alreadyKnown" | "stale";

/** `null` when the change applied; otherwise the notice key the UI shows. */
export function backupTrustNotice(outcome: BackupTrustChange): BackupTrustNotice | null {
  return outcome === "recorded" ? null : outcome;
}

/**
 * One friend's trust state. `trusted` is this account's choice; `trustsBack` the friend's. Only
 * both directions plus a verified copy mean protection; `holdingBytes` is a separate fact (the
 * friend's copy kept here).
 */
export type BuddyProtection = "none" | "requested" | "trusted" | "mutual" | "verified";

export function buddyProtection(buddy: BackupBuddyStatus | undefined): BuddyProtection {
  if (!buddy?.trusted) return buddy?.trustsBack ? "requested" : "none";
  if (!buddy.trustsBack) return "trusted";
  return buddy.verifiedAtMs === null ? "mutual" : "verified";
}

/**
 * Friends whose newest backup this account can rely on: both sides trust and the friend has
 * proved it holds the newest copy. One-sided trust and unchecked mutual trust never count.
 */
export function protectingBuddies(status: AccountBackupStatus | null): BackupBuddyStatus[] {
  if (!status?.enabled) return [];
  return backupStatusDetails(status).buddies.filter(buddy =>
    buddy.trusted && buddy.trustsBack && buddy.verifiedAtMs !== null);
}

/** Friends whose backup this account actually keeps here (`holdingBytes` is the proof). */
export function holdingBuddies(status: AccountBackupStatus | null): BackupBuddyStatus[] {
  return backupStatusDetails(status).buddies.filter(buddy => buddy.holdingBytes !== null);
}

export function backupIsStale(status: AccountBackupStatus, now: number): boolean {
  if (!status.enabled || !status.ownBackup) return false;
  let trusted = false;
  let latestCheck: number | null = null;
  const details = backupStatusDetails(status);
  if (details.unavailable) return true;
  for (const buddy of details.buddies) {
    if (!buddy.trusted) continue;
    trusted = true;
    if (buddy.trustsBack && buddy.verifiedAtMs !== null) {
      latestCheck = Math.max(latestCheck ?? buddy.verifiedAtMs, buddy.verifiedAtMs);
    }
  }
  if (!trusted) return false;
  const latest = latestCheck ?? status.ownBackup.createdAtMs;
  return now - latest >= 14 * 24 * 60 * 60 * 1000;
}
