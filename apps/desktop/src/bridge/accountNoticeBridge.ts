import { invoke } from "@tauri-apps/api/core";
import type { Locale } from "../i18n/locale";

/** What this account's notification settings allow its light runtime to raise. */
export interface AccountNoticePolicy {
  /** Direct-message notices on or off; a light runtime serves direct messages and calls. */
  policy: "none" | "direct";
  showContent: boolean;
  /** Timed chat mutes (`dm:<peer>` or `group:<id>`) ending at epoch milliseconds. */
  mutedUntil: Record<string, number>;
}

/** The language for the fixed notice words; `null` follows the system language. */
export type AccountNoticeLanguage = Locale | null;

/** Saves the active account's notice policy for its light runtime; best effort. */
export async function saveAccountNoticePolicy(policy: AccountNoticePolicy): Promise<void> {
  await invoke("set_account_notice_policy", { policy }).catch(() => undefined);
}

/** Saves the active account's notice language for its light runtime; best effort. */
export async function saveAccountNoticeLanguage(language: AccountNoticeLanguage): Promise<void> {
  await invoke("set_account_notice_language", { language }).catch(() => undefined);
}
