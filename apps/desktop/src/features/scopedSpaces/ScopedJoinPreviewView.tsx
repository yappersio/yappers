import { Link2 } from "lucide-react";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { userTextLang } from "../../shared/theme/userTextLang";
import { inviteCardFacts } from "../messageBody/inviteCardModel";
import { inviteCardLines } from "../messageBody/SpaceInviteCard";
import { scopedJoinPreviewIsFull, type JoinPreviewState } from "./scopedJoinPreview";

export function ScopedJoinPreviewView({ preview, onRetry, full = scopedJoinPreviewIsFull(preview), showFullNotice = true }: {
  preview: JoinPreviewState; onRetry(): void; full?: boolean; showFullNotice?: boolean;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.messageBody.invite;
  const facts = inviteCardFacts(preview.phase === "ready" && preview.answer !== null
    ? { kind: "answer", preview: preview.answer } : preview.phase === "failed"
      ? { kind: "failed" } : { kind: "waiting" });
  const lines = inviteCardLines(facts, preview.answer?.linkKind ?? "join", text, Date.now(), localeTag);
  const retry = !full && facts.tone === "unreachable";
  return <div data-scope="space-join" data-part="preview" aria-live="polite" aria-atomic="true"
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
        <strong dir="auto" lang={facts.name === null ? undefined : userTextLang(facts.name)}>{lines.title}</strong>
        {lines.lines.map((line, index) => <p key={index} data-type="caption">{line}</p>)}
        {full
          ? showFullNotice && <p data-type="caption" role="status">{messages.scopedSpaces.spaceFull}</p>
          : lines.status !== null && <p data-type="caption">{lines.status}</p>}
        {preview.answer?.details?.admission === "invite_only" &&
          <p data-type="caption">{messages.scopedSpaces.joinPreviewInviteOnly}</p>}
      </div>
      {retry && <HubButton type="button" size="sm" variant="secondary" onClick={onRetry}>{text.retry}</HubButton>}
    </>}
  </div>;
}
