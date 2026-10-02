import { ArrowDownLeft, ArrowUpRight, Trash2, RefreshCw } from "lucide-react";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Link } from "react-router";

import {
  cancelDelivery,
  commandErrorCode,
  retryDelivery,
  type ActivityItemSnapshot,
  type DeliveryActionResponse,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { formatBytes, formatDateTime } from "../../i18n/format";
import { userTextLang } from "../../shared/theme/userTextLang";
import { SheetPanel } from "../../shared/ui/overlay/HubSheet";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { buildConversationRoute, productLocationState } from "../../app/router/routeDescriptors";
import { useContextColumn } from "../../app/shell/RegionSlots";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { appLockCovers, appLockStore } from "../lock/appLockStore";
import {
  activityDeliveryIssue,
  activityDeliveryTone,
  activityDisplayState,
  createActivityActionScope,
  type ActivityActionResult,
} from "./activityDeliveryModel";
import { activityStore, useActivityStore } from "./activityStore";
import { activityTimestampIso } from "./ActivityItems";

type ActionTone = "pending" | "success" | "warning" | "error";

/**
 * The selected stream item's details (design-system 10.16, C): the metadata
 * list, the action result line, Retry delivery and Cancel delivery (through
 * the confirmation service, neutral tone). Content for `ContextSlot`, on the
 * sheet's panel inset.
 */
export function ActivityDetails({
  item,
  peerName,
  onChanged,
}: {
  item: ActivityItemSnapshot;
  peerName: string;
  onChanged(): void;
}) {
  const { localeTag, messages } = useI18n();
  const confirm = useConfirm();
  const context = useContextColumn();
  const [pending, setPending] = useState(false);
  const busy = useRef(false);
  const operationOwner = useRef<object | null>(null);
  const generation = useRef(0);
  const scopes = useRef(new Set<ReturnType<typeof createActivityActionScope>>());
  const mounted = useRef(false);
  const latest = useRef({ item, open: true });
  latest.current = { item, open: context.mode === "none" || context.shown };
  // Subscribed, so an account switch or a lock re-renders and re-keys the result (review R3-07).
  const accountKey = useSyncExternalStore(
    subscribeActivityAccount,
    readActivityAccount,
    readActivityAccount,
  );
  const resultKey = JSON.stringify([accountKey, item.peerAccountId, item.deliveryId]);
  const result = useActivityStore((state) => state.actionResults[resultKey] ?? null);
  const issue = activityDeliveryIssue(item);

  useEffect(() => {
    mounted.current = true;
    generation.current += 1;
    busy.current = false;
    operationOwner.current = null;
    setPending(false);
    return () => {
      mounted.current = false;
      generation.current += 1;
      busy.current = false;
      operationOwner.current = null;
      for (const scope of scopes.current) scope.dispose();
      scopes.current.clear();
    };
  }, [item.deliveryId, item.peerAccountId, accountKey, latest.current.open]);

  function releaseOperation(owner: object) {
    if (operationOwner.current !== owner) return;
    operationOwner.current = null;
    busy.current = false;
    if (mounted.current) setPending(false);
  }

  function actionScope(owner: object) {
    const run = generation.current;
    const scope = createActivityActionScope(readActivityAccount, subscribeActivityAccount, () =>
      mounted.current && latest.current.open && generation.current === run &&
      latest.current.item.deliveryId === item.deliveryId &&
      latest.current.item.peerAccountId === item.peerAccountId,
      () => releaseOperation(owner));
    scopes.current.add(scope);
    return scope;
  }

  function remember(value: ActivityActionResult) {
    activityStore.getState().rememberAction(resultKey, value);
  }

  function abandon(owner: object, scope: ReturnType<typeof actionScope>) {
    releaseOperation(owner);
    scope.dispose();
    scopes.current.delete(scope);
  }

  async function retry() {
    if (busy.current || !activityDeliveryIssue(latest.current.item).retryAvailable) return;
    const owner = {};
    operationOwner.current = owner;
    const scope = actionScope(owner);
    if (!scope.isCurrent()) {
      abandon(owner, scope);
      return;
    }
    busy.current = true;
    setPending(true);
    try {
      const response = await retryDelivery(item.peerAccountId, item.deliveryId);
      if (!scope.isCurrent()) return;
      remember({ kind: "retry", outcome: response.retry ?? null,
        completedAtMs: response.retry?.completedAtMs ?? Date.now() });
      onChanged();
    } catch (error) {
      if (!scope.isCurrent()) return;
      remember({ kind: "error", code: commandErrorCode(error), completedAtMs: Date.now() });
    } finally {
      abandon(owner, scope);
    }
  }

  async function cancel() {
    if (busy.current || !activityDeliveryIssue(latest.current.item).cancelAvailable) return;
    const owner = {};
    operationOwner.current = owner;
    const scope = actionScope(owner);
    const revision = item.deliveryRevision;
    const freshTarget = () => scope.isCurrent() && latest.current.item.deliveryRevision === revision &&
      activityDeliveryIssue(latest.current.item).cancelAvailable;
    if (!freshTarget()) {
      abandon(owner, scope);
      return;
    }
    busy.current = true;
    setPending(true);
    try {
      const confirmed = await confirm<DeliveryActionResponse>({
      title: messages.activity.confirmCancel,
      description: messages.activity.confirmCancelDescription(peerName),
      confirmLabel: messages.activity.cancelDelivery,
      cancelLabel: messages.activity.keep,
      tone: "neutral",
      target: { key: `cancel-delivery:${resultKey}:${revision}`, isCurrent: freshTarget,
        invalidatedMessage: messages.activity.targetChanged },
      action: async (signal) => {
        const changed = { ok: false, message: messages.activity.targetChanged } as const;
        if (signal.aborted || !freshTarget()) return changed;
        try {
          const value = await cancelDelivery(item.peerAccountId, item.deliveryId);
          if (signal.aborted || !scope.isCurrent()) return changed;
          return { ok: true, value };
        } catch (error) {
          if (signal.aborted || !scope.isCurrent()) return changed;
          return { ok: false, message: messages.activity.actionError(commandErrorCode(error)) };
        }
      },
    });
      if (confirmed.status !== "confirmed" || confirmed.value === undefined || !scope.isCurrent()) {
        return;
      }
      remember({ kind: "cancel", state: confirmed.value.state,
        mailboxDelete: confirmed.value.mailboxDelete, completedAtMs: Date.now() });
      onChanged();
    } finally {
      abandon(owner, scope);
    }
  }

  const feedback = result === null ? null : activityActionFeedback(result, messages.activity);
  const conversationAccountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : null,
  );

  return (
    <SheetPanel>
      {/* Who and what first, in words; the technical record under it (THEME2). */}
      <header className="activity-details-summary">
        <span className="activity-details-direction" aria-hidden="true">
          {item.direction === "incoming" ? <ArrowDownLeft size={18} /> : <ArrowUpRight size={18} />}
        </span>
        <span className="activity-details-copy">
          <strong data-type="panel-title" lang={userTextLang(peerName)}>
            {peerName}
          </strong>
          <span data-type="caption">
            {messages.activity.packetKind(item.packetKind)}
            {" \u00b7 "}
            {messages.activity.direction(item.direction)}
          </span>
          <span data-type="caption" data-state={activityDisplayState(item)}
            data-tone={activityDeliveryTone(item)} data-attention={issue.needsUserAction ? "" : undefined}
            className="activity-details-state">
            {messages.activity.state(activityDisplayState(item))}
            {" \u00b7 "}
            {formatDateTime(item.createdAtMs, localeTag)}
          </span>
        </span>
      </header>
      <section className="activity-delivery-explanation"
        aria-label={messages.activity.deliveryExplanation}>
        {(issue.reason !== "none" || issue.source === "unknown") &&
          <p>{messages.activity.deliveryReason(issue.reason)}</p>}
        <p data-type="caption">{messages.activity.deliveryRecovery(issue.recovery)}</p>
        <p data-type="caption">
          {messages.activity.lastAttempt}:{" "}
          {formatDateTime(item.localDelivery?.lastAttemptAtMs ?? null, localeTag)}
        </p>
        <p data-type="caption" className="activity-delivery-source">
          {messages.activity.deliverySource(issue.source)}
        </p>
        {conversationAccountId !== null &&
          (issue.recovery === "open_conversation" || issue.recovery === "check_other_device") &&
          <Link to={buildConversationRoute(item.peerAccountId)}
            state={productLocationState(conversationAccountId)}>
            {messages.activity.openConversation}
          </Link>}
      </section>
      <div className="activity-action-feedback" aria-live="polite" aria-atomic="true"
        aria-busy={pending}>
        <HubCallout title={messages.activity.lastManualAction}
          tone={pending || feedback === null || feedback.tone === "pending" ? "neutral" :
            feedback.tone === "success" ? "positive" : feedback.tone === "error" ? "danger" : "warning"}
          role={feedback?.tone === "error" || feedback?.tone === "warning" ? "alert" : "status"}>
          {pending ? <p>{messages.activity.actionPending}</p> : feedback !== null && result !== null ? <>
            <p>{feedback.message}</p>
            {result.kind === "retry" && result.outcome !== null &&
              <>
                {result.outcome.reason !== "none" &&
                  <p>{messages.activity.deliveryReason(result.outcome.reason)}</p>}
                <p data-type="caption">
                  {messages.activity.lastAttempt}:{" "}
                  {formatDateTime(result.outcome.attemptedAtMs, localeTag)}
                </p>
              </>}
            <time dateTime={activityTimestampIso(result.completedAtMs)}>
              {formatDateTime(result.completedAtMs, localeTag)}
            </time>
          </> : <p>{messages.activity.noManualAction}</p>}
        </HubCallout>
      </div>
      {(issue.retryAvailable || issue.cancelAvailable) && <div className="activity-details-actions">
        {issue.retryAvailable && <HubButton type="button" busy={pending} disabled={pending}
          icon={<RefreshCw aria-hidden="true" size={15} />} onClick={() => void retry()}>
          {messages.activity.retry}
        </HubButton>}
        {issue.cancelAvailable && <HubButton type="button" variant="danger" disabled={pending}
          icon={<Trash2 aria-hidden="true" size={15} />} onClick={() => void cancel()}>
          {messages.activity.cancelDelivery}
        </HubButton>}
      </div>}
      <h3 className="activity-details-heading" data-type="section-label">
        {messages.activity.technicalDetails}
      </h3>
      <dl className="activity-metadata">
        <MetaRow label={messages.activity.packetId} value={item.packetId} />
        <MetaRow label={messages.activity.deliveryId} value={item.deliveryId} />
        <MetaRow label={messages.activity.contentType} value={item.contentType} />
        <MetaRow
          label={messages.activity.size}
          value={formatBytes(item.byteCount, localeTag, messages.common.units)}
        />
        <MetaRow
          label={messages.activity.localRecordDevice}
          value={
            `${item.localDeviceId} \u00b7 ${messages.common.generation(item.localDeviceGeneration)}`
          }
        />
        <MetaRow
          label={messages.activity.attempt}
          value={String(item.localDelivery?.attemptCount ?? "-")}
        />
        <MetaRow
          label={messages.activity.lastAttempt}
          value={formatDateTime(item.localDelivery?.lastAttemptAtMs ?? null, localeTag)}
        />
        <MetaRow
          label={messages.activity.nextAttempt}
          value={formatDateTime(item.localDelivery?.nextRetryAtMs ?? null, localeTag)}
        />
        <MetaRow
          label={messages.activity.terminalTime}
          value={formatDateTime(item.localDelivery?.terminalAtMs ?? null, localeTag)}
        />
        {result?.kind === "retry" && result.outcome?.failureStage != null &&
          <MetaRow
            label={messages.activity.failureStage}
            value={messages.activity.failureStageLabel(result.outcome.failureStage)}
          />}
        {result?.kind === "retry" && result.outcome?.failureCode != null &&
          <MetaRow label={messages.activity.failureCode} value={String(result.outcome.failureCode)} />}
      </dl>
    </SheetPanel>
  );
}

function readActivityAccount(): string | null {
  const state = canonicalStore.getState().loadState;
  if (appLockCovers() || state.kind !== "ready" || state.snapshot.account.state !== "ready" ||
    state.snapshot.account.backupPending) return null;
  const account = state.snapshot.account;
  return JSON.stringify([account.accountId, account.deviceId, account.deviceGeneration]);
}

function subscribeActivityAccount(listener: () => void): () => void {
  const canonical = canonicalStore.subscribe(listener);
  const lock = appLockStore.subscribe(listener);
  return () => { canonical(); lock(); };
}

export function activityActionFeedback(result: ActivityActionResult,
  text: ReturnType<typeof useI18n>["messages"]["activity"]): { tone: ActionTone; message: string } {
  if (result.kind === "error") return { tone: "error", message: text.actionError(result.code) };
  if (result.kind === "cancel") return { tone: result.mailboxDelete === "failed" ? "warning" : "success",
    message: text.cancelResult(result.state, result.mailboxDelete) };
  return { tone: result.outcome?.outcome === "delivered" ? "success" : "pending",
    message: text.retryOutcome(result.outcome?.outcome ?? null) };
}

function MetaRow({ label, value }: { label: string; value: string }) {
  return (
    <div>
      <dt>{label}</dt>
      <dd>{value}</dd>
    </div>
  );
}
