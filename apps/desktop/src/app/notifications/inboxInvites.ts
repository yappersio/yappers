import { inboxStore, persistInbox } from "./inboxStore";
export async function inviteFingerprint(link: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(link));
  return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}
/** The existing invitation preview supplies its Space identity; no ticket is kept in the inbox. */
export async function noteInboxInviteSpace(
  accountId: string,
  link: string,
  space: string,
): Promise<void> {
  const hash = await inviteFingerprint(link);
  const state = inboxStore.getState();
  if (state.accountId !== accountId) return;
  const items = state.document.items.map((item) =>
    item.source.type === "invite" && item.source.linkHash === hash && item.source.space !== space
      ? { ...item, source: { ...item.source, space } }
      : item,
  );
  if (items.some((item, i) => item !== state.document.items[i])) {
    inboxStore.setState({ document: { ...state.document, items } });
    // Keep the enrichment in the same account document as the notification.
    persistInbox();
  }
}
