import { useSyncExternalStore } from "react";
import { freshChatPreferences, parseChatPreferences, type ChatMode, type ChatPreferences, type ChatKey } from "./chatModel";
import { accountStorage } from "../../shared/storage/scopedStorage";

const cache = new Map<string, ChatPreferences>();
const listeners = new Set<() => void>();
const key = (account: string) => `hub.chats.v1:${account}`;
export function readChatPreferences(account: string): ChatPreferences {
  const held = cache.get(account); if (held) return held;
  let value: ChatPreferences | null = null;
  try { const raw = accountStorage.getItem(key(account)); if (raw && raw.length <= 131_072) value = parseChatPreferences(JSON.parse(raw)); } catch { /* unavailable storage starts fresh */ }
  const prefs = value ?? freshChatPreferences(); cache.set(account, prefs); return prefs;
}
export function updateChatPreferences(account: string, edit: (prefs: ChatPreferences) => ChatPreferences): void {
  const value = edit(readChatPreferences(account)); if (!parseChatPreferences(value)) return;
  cache.set(account, value);
  try { accountStorage.setItem(key(account), JSON.stringify(value)); } catch { /* this session retains the choice */ }
  for (const listener of listeners) listener();
}
export function setChatMode(account: string, mode: ChatMode): void { updateChatPreferences(account, prefs => ({ ...prefs, mode })); }
export function toggleChatFlag(account: string, flag: "pinned" | "archived" | "muted", chat: ChatKey): void {
  updateChatPreferences(account, prefs => ({ ...prefs, [flag]: prefs[flag].includes(chat) ? prefs[flag].filter(key => key !== chat) : prefs[flag].length < 512 ? [...prefs[flag], chat] : prefs[flag] }));
}
export function subscribeChatPreferences(listener: () => void): () => void { listeners.add(listener); return () => listeners.delete(listener); }
export function useChatPreferences(account: string): ChatPreferences { return useSyncExternalStore(subscribeChatPreferences, () => readChatPreferences(account), () => readChatPreferences(account)); }
let onboardingMode: ChatMode | null = null;
export function chooseOnboardingMode(mode: ChatMode): void { onboardingMode = mode; }
export function adoptOnboardingMode(account: string): void { if (onboardingMode !== null && readChatPreferences(account).mode === null) setChatMode(account, onboardingMode); onboardingMode = null; }
