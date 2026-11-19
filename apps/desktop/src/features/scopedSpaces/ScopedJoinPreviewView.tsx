import { Link2 } from "lucide-react";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { ScopedJoinHistoryChoice } from "../../bridge/scopedHistoryBridge";
import { inviteCardFacts } from "../messageBody/inviteCardModel";
import { inviteCardLines } from "../messageBody/SpaceInviteCard";
import { JOIN_HISTORY_DEFAULT, JoinHistoryField } from "./JoinHistoryField";
import { scopedJoinPreviewIsFull, type JoinPreviewState } from "./scopedJoinPreview";

/**
 * What a join link holds, and, when `showHistory`, the one history line
 * every invite accept surface shows (S7). The line sits outside the live
 * region so a preview refresh never re-announces the control.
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
      className="hub-has-scope hub-scope-space-join hub-has-part hub-part-preview"
    >
      {preview.phase !== "idle" && <>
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
        </div>
        {retry && <HubButton type="button" size="sm" variant="secondary" onClick={onRetry}>{text.retry}</HubButton>}
      </>}
    </div>
    {historyShown && <JoinHistoryField value={history} onChange={(value) => onHistoryChange?.(value)} phone="select" />}
  </>;
}
