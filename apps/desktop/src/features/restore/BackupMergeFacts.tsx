// Owner request 2026-11-06: the short list a friend's copy shows before it merges on a working
// device: when it was made, who keeps it, and what it would add (friends, Spaces, settings), each
// row only when it adds something. Names render as typed, never ids.

import type { BackupMergeReview } from "../../bridge/backend";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";

import { mergeNames, type MergeSummary } from "./restoreModel";

export function BackupMergeFacts({ review, summary }: { review: BackupMergeReview; summary: MergeSummary | null }) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices.restore;
  const merge = text.ask.merge;
  const holder = review.holderName?.trim() || null;
  const fact = (label: string, value: string, userText = false) => (
    <div key={label} data-scope="restore-confirm" data-part="fact" className="hub-has-scope hub-scope-restore-confirm hub-has-part hub-part-fact">
      <dt data-type="caption">{label}</dt>
      <dd dir={userText ? "auto" : undefined} data-user-text={userText ? "" : undefined}>{value}</dd>
    </div>
  );
  return (
    <dl data-scope="restore-confirm" data-part="facts" className="hub-has-scope hub-scope-restore-confirm hub-has-part hub-part-facts">
      {review.createdAtMs !== null && fact(text.confirmMade, formatDateTime(review.createdAtMs, localeTag))}
      {holder !== null && fact(merge.keptBy, holder, true)}
      {summary !== null && summary.friends.length > 0 && fact(merge.friends, mergeNames(summary.friends), true)}
      {summary !== null && summary.spaces.length > 0 && fact(merge.spaces, mergeNames(summary.spaces), true)}
      {summary !== null && summary.settings > 0 && fact(merge.settings, String(summary.settings))}
    </dl>
  );
}
