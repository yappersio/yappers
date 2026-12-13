import type { McpApproval } from "../../bridge/localBotMcpBridge";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { ScopePerson } from "./scopeModel";

interface YappFile {
  path: string;
  bytes: number;
}

function yappFiles(value: unknown): YappFile[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((file: unknown) => {
    if (typeof file !== "object" || file === null) return [];
    const { path, bytes } = file as Record<string, unknown>;
    return typeof path === "string" && typeof bytes === "number" ? [{ path, bytes }] : [];
  });
}

/**
 * One action the agent waits on: what it would do, so the owner can judge it. A reply for the
 * owner shows its exact text; a Yapp shows its name, description, files with sizes, where it
 * goes and its bundle hash. Every member-written or agent-written part is text only.
 */
export function ApprovalCard({ approval, friends, busy, onDecide }: {
  approval: McpApproval;
  friends: ScopePerson[];
  busy: boolean;
  onDecide(approve: boolean): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.bots.ai;
  const { account, space, channel, text: body, name, description, save, bundle_hash: hash } =
    approval.targets;
  const person = typeof account === "string"
    ? friends.find((friend) => friend.account === account)?.name ?? shortId(account) : null;
  const minutes = Math.max(0, Math.ceil((approval.expires_at_ms - Date.now()) / 60_000));
  const yapp = approval.tool === "create_yapp";
  return (
    <div className="my-bots-room">
      <strong data-type="row-title">{approval.tool}</strong>
      {yapp && typeof name === "string" && (
        <p data-type="caption">{text.approvalYapp}: <span data-user-text="">{name}</span></p>
      )}
      {yapp && typeof description === "string" && description && (
        <p data-type="caption" data-user-text="">{description}</p>
      )}
      {person && <p data-type="caption">{text.friend}: <span data-user-text="">{person}</span></p>}
      {typeof space === "string" && <p data-type="caption">{text.space}: <code>{shortId(space)}</code></p>}
      {typeof channel === "string" && <p data-type="caption">{text.approvalChannel}: <code>{shortId(channel)}</code></p>}
      {yapp && save === true && <p data-type="caption">{text.approvalKeep}</p>}
      {yapp && (
        <>
          <p data-type="caption">{text.approvalFiles}</p>
          <pre className="my-bots-output" data-user-text="" tabIndex={0}>
            {yappFiles(approval.targets.files)
              .map((file) => `${file.path}  ${formatBytes(file.bytes, localeTag, messages.common.units)}`).join("\n")}
          </pre>
          {typeof hash === "string" && (
            <p data-type="caption">{text.approvalBundle}: <code>{shortId(hash)}</code></p>
          )}
        </>
      )}
      {approval.tool === "send_user_dm" && typeof body === "string" && (
        <pre className="my-bots-output" data-user-text="" tabIndex={0}>{body}</pre>
      )}
      <p data-type="caption">{text.expiresIn(minutes)}</p>
      <div className="my-bots-pair">
        <HubButton type="button" variant="primary" disabled={busy}
          onClick={() => onDecide(true)}>{text.approve}</HubButton>
        <HubButton type="button" variant="secondary" disabled={busy}
          onClick={() => onDecide(false)}>{text.refuse}</HubButton>
      </div>
    </div>
  );
}
