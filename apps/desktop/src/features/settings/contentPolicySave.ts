import type { ContentResourcePolicyInput, ContentResourceSettings } from "../../bridge/backend";
import type { ContentResourceImpact } from "../../bridge/contentResourceBridge";

/** Preview and commit exactly the captured draft. Edits/read refreshes/session changes
 * invalidate the whole attempt; there is no automatic reapplication of a later draft. */
export async function saveContentPolicyDraft(input: ContentResourcePolicyInput, deps: {
  current(): boolean;
  preview(input: ContentResourcePolicyInput): Promise<ContentResourceImpact>;
  confirm(impact: ContentResourceImpact): Promise<boolean>;
  save(input: ContentResourcePolicyInput): Promise<ContentResourceSettings>;
}) {
  if (!deps.current()) return null;
  const impact = await deps.preview(input);
  if (!deps.current()) return null;
  if (impact.releaseCount > 0 && !(await deps.confirm(impact))) return null;
  if (!deps.current()) return null;
  const result = await deps.save(input);
  return deps.current() ? result : null;
}
