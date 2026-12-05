import { Link2 } from "lucide-react";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import type { ScopedJoinHistoryChoice } from "../../bridge/scopedHistoryBridge";
import { inviteCardFacts } from "../messageBody/inviteCardModel";
import { inviteCardLines } from "../messageBody/SpaceInviteCard";
import { JOIN_HISTORY_DEFAULT, JoinHistoryField } from "./JoinHistoryField";
import { scopedJoinPreviewIsFull, type JoinPreviewState } from "./scopedJoinPreview";

export type JoinPreviewNoticeKind = "loading" | "failed" | "stillJoin";

/**
 * What the join screen says about its preview, and the one action it offers (pure). A link the
 * reader entered is looked at by itself (`createScopedJoinPreview`), so there is no "load" step:
 * waiting for the look to start reads as loading, a failure offers Try again. Join never waits
 * for it: every state that is not a final verdict says the reader can still join.
 */
export function joinPreviewNotice(
  preview: JoinPreviewState,
): { kind: JoinPreviewNoticeKind; action: "retry" | null } | null {
  switch (preview.phase) {
    case "idle":
    case "loading":
      return { kind: "loading", action: null };
    case "failed":
      return { kind: "failed", action: "retry" };
    case "ready":
      switch (preview.answer?.status) {
        case "unreachable":
        case "needsUpdate":
        case "needsClick":
          return { kind: "stillJoin", action: null };
        default:
          return null;
      }
  }
}

/**
 * What a join link holds, and, when `showHistory`, the one history line
 * every invite accept surface shows (S7). The line sits outside the live
 * region so a preview refresh never re-announces the control. Before a
 * preview is asked for, while it loads, when it failed or cannot load
 * (`access`), the region says so and that Join still works, with Load
 * preview or Try again where a look can go out.
 */
export function ScopedJoinPreviewView({
  preview,
  onRetry,
  full = scopedJoinPreviewIsFull(preview),
  showFullNotice = true,
  showHistory = false,
  history = JOIN_HISTORY_DEFAULT,
  onHistoryChange,
}: {
  preview: JoinPreviewState;
  onRetry(): void;
  full?: boolean;
  showFullNotice?: boolean;
  /** The link can join: the history window line shows. */
  showHistory?: boolean;
  history?: ScopedJoinHistoryChoice;
  onHistoryChange?(value: ScopedJoinHistoryChoice): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.messageBody.invite;
  const noticeText = messages.scopedSpaces.joinPreviewNotice;
  const notice = joinPreviewNotice(preview);
  const answered = preview.phase === "ready";
  const facts = inviteCardFacts(preview.phase === "ready" && preview.answer !== null
    ? { kind: "answer", preview: preview.answer } : preview.phase === "failed"
      ? { kind: "failed" } : { kind: "waiting" });
  const lines = inviteCardLines(facts, preview.answer?.linkKind ?? "join", text, Date.now(), localeTag);
  const retry = !full && facts.tone === "unreachable";
  // S35/round 5: under FROM_GRANT a joiner holds only from its grant, so no
  // window is offered and the line is left out.
  const historyShown = showHistory && facts.historyPolicy !== "fromGrant";
  return <>
    <div data-scope="space-join" data-part="preview" aria-live="polite" aria-atomic="true"
      aria-busy={preview.phase === "loading"}
      data-notice={notice?.kind}
      className="hub-has-scope hub-scope-space-join hub-has-part hub-part-preview"
    >
      {answered ? <>
        <span data-scope="space-join" data-part="preview-icon" aria-hidden="true"
          className="hub-has-scope hub-scope-space-join hub-has-part hub-part-preview-icon"
        >
          {facts.name === null ? <Link2 /> : <HubAvatar name={facts.name} seed={facts.spaceId ?? facts.name}
            size="lg" standalone={false} />}
        </span>
        <div data-scope="space-join" data-part="preview-copy"
          className="hub-has-scope hub-scope-space-join hub-has-part hub-part-preview-copy"
        >
          <strong dir="auto" data-user-text={facts.name === null ? undefined : ""}>{lines.title}</strong>
          {lines.lines.map((line, index) => <p key={index} data-type="caption">{line}</p>)}
          {full
            ? showFullNotice && <p data-type="caption" role="status">{messages.scopedSpaces.spaceFull}</p>
            : lines.status !== null && <p data-type="caption">{lines.status}</p>}
          {preview.answer?.details?.admission === "invite_only" &&
            <p data-type="caption">{messages.scopedSpaces.joinPreviewInviteOnly}</p>}
          {!full && notice?.kind === "stillJoin" && <p data-type="caption">{noticeText.stillJoin}</p>}
        </div>
        {retry && <HubButton type="button" size="sm" variant="secondary" onClick={onRetry}>{text.retry}</HubButton>}
      </> : notice !== null && <>
        <span data-scope="space-join" data-part="preview-icon" aria-hidden="true"
          className="hub-has-scope hub-scope-space-join hub-has-part hub-part-preview-icon"
        >
          {notice.kind === "loading" ? <HubSpinner size={20} /> : <Link2 />}
        </span>
        <div data-scope="space-join" data-part="preview-copy"
          className="hub-has-scope hub-scope-space-join hub-has-part hub-part-preview-copy"
        >
          <p data-type="caption">{noticeText[notice.kind]}</p>
        </div>
        {notice.action === "retry" &&
          <HubButton type="button" size="sm" variant="secondary" onClick={onRetry}>{noticeText.retry}</HubButton>}
      </>}
    </div>
    {historyShown && <JoinHistoryField value={history} onChange={(value) => onHistoryChange?.(value)} phone="select" />}
  </>;
}
