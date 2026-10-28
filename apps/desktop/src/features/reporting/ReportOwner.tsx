import { watchReportDelivery } from "./watchReportDelivery";
import { useEffect, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore, canonicalStore } from "../../state/canonical/canonicalStore";
import { submitReport } from "../../bridge/reportingBridge";
import { HubSheet, SheetPanel } from "../../shared/ui/overlay/HubSheet";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { runBlockMember } from "../scopedSpaces/memberRelation";
import { personCallLinesNow, withCallLines } from "../calls/callImpact";
import {
  canSubmit,
  pendingReportSteps,
  REASONS,
  validNote,
  type ReportDraft,
  type ReportTarget,
} from "./reportModel";
import { reportStore } from "./reportStore";
import { reportQueueStore } from "./reportQueueStore";
import { ScopedReports } from "./ScopedReports";
import "./reporting.css";
const randomHex = (size: number) =>
  [...crypto.getRandomValues(new Uint8Array(size))]
    .map((n) => n.toString(16).padStart(2, "0"))
    .join("");
export function ReportOwner() {
  const { messages } = useI18n();
  const queue = reportQueueStore();
  const target = reportStore((s) => s.target),
    account = reportStore((s) => s.account);
  const load = useCanonicalStore((s) => s.loadState);
  const current =
    load.kind === "ready" && load.snapshot.account.state === "ready"
      ? load.snapshot.account.accountId
      : "";
  useEffect(() => {
    if (target && account !== current) reportStore.getState().close();
  }, [target, account, current]);
  useEffect(() => {
    if (queue.space && queue.account !== current) queue.close();
  }, [queue, current]);
  if (queue.space && queue.account === current)
    return (
      <HubSheet
        presentation="overlay"
        open
        width={480}
        onClose={queue.close}
        title={messages.reporting.reports}
        closeLabel={messages.common.close}
      >
        <SheetPanel>
          <ScopedReports spaceId={queue.space} />
        </SheetPanel>
      </HubSheet>
    );
  return target && account === current ? (
    <ReportSheet
      key={`${account}:${target.kind}:${target.accountId}:${target.messageId}:${target.spaceId}`}
      target={target}
      account={account}
    />
  ) : null;
}
export function ReportSheet({ target, account }: { target: ReportTarget; account: string }) {
  const { messages } = useI18n(),
    text = messages.reporting;
  const confirm = useConfirm();
  const [draft, setDraft] = useState<ReportDraft>(() => ({
    nonce: randomHex(16),
    createdAtMs: Date.now(),
    target,
    reason: 0,
    note: "",
    include: false,
    block: false,
  }));
  const [busy, setBusy] = useState(false);
  const progress = useRef({ saved: false, blocked: false });
  const load = useCanonicalStore((s) => s.loadState);
  const contact =
    load.kind === "ready" && load.snapshot.account.state === "ready"
      ? load.snapshot.account.contacts.find((c) => c.accountId === target.accountId)
      : null;
  const canBlock =
    target.accountId !== null && target.accountId !== account && contact?.state !== "blocked";
  const close = () => {
    if (!busy) reportStore.getState().close();
  };
  async function submit() {
    const frozen = {
      ...draft,
      target: { ...target, evidence: target.evidence.map((e) => ({ ...e })) },
    };
    const notices: string[] = [];
    const result = await confirm({
      title: text.report,
      description: withCallLines(
        text.destination(target.spaceName),
        frozen.block && target.accountId
          ? personCallLinesNow(messages.calls, target.name, target.accountId, true)
          : [],
      ),
      tone: "danger",
      confirmLabel: text.report,
      details: (
        <div className="report-review">
          <strong>{target.name}</strong>
          <p>{text.reasons[frozen.reason - 1]}</p>
          <p dir="auto">{frozen.note}</p>
          <p>{frozen.include ? text.consentIncluded : text.consent}</p>
          {frozen.block && <p>{text.block}</p>}
        </div>
      ),
      target: {
        key: `report:${account}:${frozen.nonce}`,
        isCurrent: () => {
          const state = canonicalStore.getState().loadState;
          return (
            reportStore.getState().target === target &&
            state.kind === "ready" &&
            state.snapshot.account.state === "ready" &&
            state.snapshot.account.accountId === account
          );
        },
      },
      action: async () => {
        setBusy(true);
        try {
          const steps = pendingReportSteps(frozen, progress.current);
          if (steps.includes("save")) {
            const receipt = await submitReport(frozen);
            progress.current.saved = true;
            notices.push(
              receipt.received
                ? text.sent
                : receipt.hasRecipients
                  ? text.pending
                  : text.noRecipients,
            );
            if (!receipt.received && receipt.hasRecipients)
              watchReportDelivery(account, target.spaceId!, receipt.reportId, text.sent);
          }
          if (steps.includes("block") && target.accountId) {
            const block = await runBlockMember(
              target.accountId,
              (snapshot) => {
                canonicalStore.getState().acceptSnapshot(snapshot);
              },
              messages.people,
            );
            if (!block.ok) return block;
            progress.current.blocked = true;
          }
          return { ok: true } as const;
        } catch {
          return { ok: false, message: text.error } as const;
        } finally {
          setBusy(false);
        }
      },
    });
    if (result.status === "confirmed") reportStore.getState().close();
    for (const title of notices) toast.show({ tone: "positive", title });
  }
  return (
    <HubSheet
      presentation="overlay"
      open
      modal
      width={480}
      onClose={close}
      title={target.kind === "space" ? text.reportSpace : text.report}
      closeLabel={messages.common.close}
      description={text.help}
      className="report-sheet"
      footer={
        <HubButton
          variant="danger"
          size="lg"
          className="report-action"
          disabled={busy || !canSubmit(draft)}
          onClick={() => void submit()}
        >
          {text.report}
        </HubButton>
      }
    >
      <SheetPanel>
        <div className="report-form" data-report-sheet="">
          <strong dir="auto">{target.name}</strong>
          <p>{text.destination(target.spaceName)}</p>
          <HubSelect
            label={text.reason}
            labelVisibility="hidden"
            value={draft.reason ? String(draft.reason) : null}
            placeholder={text.chooseReason}
            options={REASONS.map((reason) => ({
              value: String(reason),
              label: text.reasons[reason - 1],
            }))}
            onValueChange={(value) => setDraft({ ...draft, reason: Number(value) })}
            disabled={busy || progress.current.saved}
          />
          <HubField label={text.note}>
            <HubTextArea
              value={draft.note}
              disabled={busy || progress.current.saved}
              aria-invalid={!validNote(draft.note)}
              onChange={(event) => setDraft({ ...draft, note: event.target.value })}
              footer={`${[...draft.note].length}/500`}
            />
          </HubField>
          {target.evidence.length > 0 && (
            <HubCheckbox
              label={text.include}
              checked={draft.include}
              disabled={busy || progress.current.saved}
              onCheckedChange={(include) => setDraft({ ...draft, include })}
            />
          )}
          {draft.include && (
            <div className="report-evidence">
              {target.evidence.map((e) => (
                <blockquote key={e.messageId}>
                  <time>{new Date(e.createdAtMs).toLocaleString()}</time>
                  <p dir="auto">{e.text}</p>
                  {e.truncated && <small>{text.truncated}</small>}
                </blockquote>
              ))}
            </div>
          )}
          {canBlock && (
            <HubCheckbox
              label={text.block}
              checked={draft.block}
              disabled={busy || progress.current.blocked}
              onCheckedChange={(block) => setDraft({ ...draft, block })}
            />
          )}
        </div>
      </SheetPanel>
    </HubSheet>
  );
}
