import { useStore } from "zustand";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedMembersKey,
  scopedRolesKey,
} from "../scopedSpaces/scopedSpaceQueryRuntime";
import {
  fetchScopedSpaceMembers,
  fetchScopedSpaceRoles,
} from "../scopedSpaces/scopedSpaceQueries";
import { usableScopedPermissions } from "../scopedSpaces/scopedSpaceCapabilities";
import { mayReadReports } from "./reportPermissions";
import { reportErrorMessage } from "./reportModel";
import { watchReportDelivery } from "./watchReportDelivery";
import { useEffect, useMemo, useRef, useState } from "react";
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
  reportModerators,
  shortNameList,
  validNote,
  type ReportDraft,
  type ReportTarget,
} from "./reportModel";
import { reportStore } from "./reportStore";
import { ScopedReports, usePersonName } from "./ScopedReports";
import "./reporting.css";
const randomHex = (size: number) =>
  [...crypto.getRandomValues(new Uint8Array(size))]
    .map((n) => n.toString(16).padStart(2, "0"))
    .join("");
export function ReportOwner() {
  const { messages } = useI18n();
  const { overlay, close } = reportStore();
  const load = useCanonicalStore((s) => s.loadState);
  const current =
    load.kind === "ready" && load.snapshot.account.state === "ready"
      ? load.snapshot.account.accountId
      : "";
  const list = useStore(scopedSpaceQueryStore, (s) =>
    s.accountId === current ? s.entries[SCOPED_SPACE_LIST_KEY] : undefined);
  const permissions = usableScopedPermissions(list?.kind === "spaceList" && overlay.kind === "queue"
    ? list.spaces.find((s) => s.spaceId === overlay.space) ?? null : null);
  useEffect(() => {
    if (overlay.kind !== "closed" && overlay.account !== current) close();
  }, [overlay, close, current]);
  if (overlay.kind === "closed" || overlay.account !== current) return null;
  if (overlay.kind === "queue") {
    return mayReadReports(permissions) && (
      <HubSheet presentation="overlay" open width={480} onClose={close}
        title={messages.reporting.reports} closeLabel={messages.common.close}>
        <SheetPanel><ScopedReports spaceId={overlay.space} permissions={permissions} /></SheetPanel>
      </HubSheet>
    );
  }
  const t = overlay.target;
  return <ReportSheet key={[current, t.kind, t.accountId, t.messageId, t.spaceId].join(":")}
    target={t} account={current} />;
}
export function ReportSheet({ target, account }: { target: ReportTarget; account: string }) {
  const { messages, localeTag } = useI18n(),
    text = messages.reporting;
  const personName = usePersonName();
  const space = target.spaceId;
  const members = useStore(scopedSpaceQueryStore, (s) =>
    space ? s.entries[scopedMembersKey(space)] : undefined);
  const roles = useStore(scopedSpaceQueryStore, (s) =>
    space ? s.entries[scopedRolesKey(space)] : undefined);
  useEffect(() => {
    if (!space) return;
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, space).catch(() => {});
    void fetchScopedSpaceRoles(scopedSpaceQueryStore, space).catch(() => {});
  }, [space]);
  const moderators = useMemo(() => members?.kind === "members" && roles?.kind === "roles"
    ? reportModerators(members.members, roles.roles, [account, target.accountId])
      .map((m) => personName(m.accountId))
    : [], [members, roles, account, target.accountId, personName]);
  const confirm = useConfirm();
  const [overlayAtOpen] = useState(() => reportStore.getState().overlay);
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
    const notices: { title: string; tone: "positive" | "info" }[] = [];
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
          <strong dir="auto">{target.name}</strong>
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
            reportStore.getState().overlay.kind === "compose" &&
            reportStore.getState().overlay === overlayAtOpen &&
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
            notices.push(receipt.received || receipt.hasRecipients
              ? { title: receipt.received ? text.sent : text.pending, tone: "positive" }
              : { title: text.noRecipients, tone: "info" });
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
        } catch (error) {
          return { ok: false, message: reportErrorMessage(error, text) } as const;
        } finally {
          setBusy(false);
        }
      },
    });
    if (result.status === "confirmed") reportStore.getState().close();
    for (const notice of notices) toast.show(notice);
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
          {target.spaceName && <p>{text.destination(target.spaceName)}</p>}
          {moderators.length > 0 && (
            <p dir="auto">{text.recipients(shortNameList(moderators, text.others, localeTag))}</p>
          )}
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
                  <small>
                    <strong dir="auto">{personName(e.authorId)}</strong>{" · "}
                    <time dateTime={new Date(e.createdAtMs).toISOString()}>
                      {new Date(e.createdAtMs).toLocaleString(localeTag)}
                    </time>
                  </small>
                  <p dir="auto">{e.text}</p>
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
