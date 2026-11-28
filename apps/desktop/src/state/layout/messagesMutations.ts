import { parseAppearance, type AppearanceConfig, type AppearanceOverrides, type MessagesAppearanceTarget } from "./appearanceSchema";
import type { MessagesDestination } from "./messagesSchema";
import type { UiLayoutDocument } from "./schema";

export function commitMessagesAppearance(document: UiLayoutDocument, target: MessagesAppearanceTarget, appearance: AppearanceConfig | AppearanceOverrides): UiLayoutDocument {
  if (target.accountId !== document.accountId) return document;
  const parsed = parseAppearance(appearance, false, new Set());
  if (parsed === null) return document;
  const messages = target.scope === "defaults"
    ? { ...document.messages, defaults: { appearance: parsed } }
    : {
        ...document.messages,
        canvas: { chats: { ...document.messages.canvas.chats, [target.chatId]: parsed } },
      };
  return JSON.stringify(messages) === JSON.stringify(document.messages) ? document : commitMessages(document, messages);
}
export function selectMessagesDestination(document: UiLayoutDocument, _destination: MessagesDestination): UiLayoutDocument { return document; }
export function rememberClassicAccount(document: UiLayoutDocument, accountId: string | null): UiLayoutDocument {
  if ((accountId !== null && (accountId.length === 0 || new TextEncoder().encode(accountId).byteLength > 256 || /[\u0000-\u001f\u007f/\\]/u.test(accountId))) || document.messages.classic.lastAccountId === accountId) return document;
  return commitMessages(document, { ...document.messages, classic: { ...document.messages.classic, lastAccountId: accountId } });
}
function commitMessages(document: UiLayoutDocument, messages: UiLayoutDocument["messages"]): UiLayoutDocument {
  return document.layoutRevision >= Number.MAX_SAFE_INTEGER ? document : { ...document, layoutRevision: document.layoutRevision + 1, messages };
}
