/** Shared text and version: a completion from an old composer cannot clear a reopened draft. */
export const dmDrafts = new Map<string, { value: string; generation: number }>();
let generation = 0;
export function keepDmDraft(key: string, value: string): void {
  dmDrafts.delete(key);
  dmDrafts.set(key, { value, generation: ++generation });
  if (dmDrafts.size > 100) dmDrafts.delete(dmDrafts.keys().next().value!);
}
export function clearDmDraft(key: string, submittedGeneration: number | undefined): boolean {
  if (dmDrafts.get(key)?.generation !== submittedGeneration) return false;
  dmDrafts.delete(key);
  return true;
}
/** Drops the kept draft of `key` whatever its version (the text it held was just sent). */
export function discardDmDraft(key: string): void {
  dmDrafts.delete(key);
}
