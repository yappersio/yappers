// A conversation's draft key (`composer/conversationDrafts.ts`, `composer/textSend.ts`): the draft
// of a direct conversation, by its conversation key.

export function dmDraftKey(key: string): string {
  return `dm:${key}`;
}
