import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useLayoutEffect, useMemo, useSyncExternalStore } from "react";
import { scopedModerationLog, scopedVoidLoss, type ModerationLogBinding } from "../../bridge/scopedModerationLogBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { listenForInvalidations } from "../../bridge/stateEvents";
import { useI18n } from "../../i18n/I18nProvider";
import { formatDateTime } from "../../i18n/format";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { appLockStore } from "../lock/appLockStore";
import { moderationLogAuthority, moderationLogBinding } from "./moderationLogAuthority";
import { createModerationLogQuery, type ModerationLogState } from "./moderationLogQuery";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export interface ModerationLogNames {
  accounts: ReadonlyMap<string, string>;
  channels: ReadonlyMap<string, string>;
  roles: ReadonlyMap<string, string>;
}
const NO_NAMES: ModerationLogNames = { accounts: new Map(), channels: new Map(), roles: new Map() };
export function ScopedModerationLog({ spaceId, names }: { spaceId: string; names: ModerationLogNames }) {
  const canonical = useCanonicalStore((state) => state);
  const binding = moderationLogBinding(canonical, spaceId);
  if (binding === null) return null;
  const key = `${binding.accountId}:${binding.localDeviceId}:${binding.localDeviceGeneration}:${spaceId}`;
  return <BoundModerationLog key={key} binding={binding} names={names} />;
}
function BoundModerationLog({ binding, names }: { binding: ModerationLogBinding; names: ModerationLogNames }) {
  const { accountId, localDeviceId, localDeviceGeneration, spaceId } = binding;
  const query = useMemo(() => createModerationLogQuery({ accountId, localDeviceId, localDeviceGeneration, spaceId }, {
    authority: () => moderationLogAuthority({ accountId, localDeviceId, localDeviceGeneration, spaceId },
      canonicalStore.getState(), appLockStore.getState(), scopedSpaceQueryStore.getState()),
    subscribeAuthority(listener) {
      const account = canonicalStore.subscribe(listener), lock = appLockStore.subscribe(listener),
        space = scopedSpaceQueryStore.subscribe(listener);
      return () => { account(); lock(); space(); };
    },
    listen: listenForInvalidations,
    read: scopedModerationLog,
  }), [accountId, localDeviceId, localDeviceGeneration, spaceId]);
  const state = useSyncExternalStore(query.subscribe, query.getSnapshot, query.getSnapshot);
  useLayoutEffect(() => { query.start(); return () => query.stop(); }, [query]);
  const confirm = useConfirm();
  const { messages } = useI18n();
  const onVoid = (lossOperationId: string) => {
    const text = messages.spaceAdmin.moderationLog;
    void confirm({
      title: text.voidTitle,
      description: text.voidDetail,
      confirmLabel: text.voidConfirm,
      tone: "danger",
      action: async () => {
        try {
          await scopedVoidLoss(spaceId, lossOperationId);
          query.refresh();
          return { ok: true };
        } catch (error) {
          return { ok: false, message: messages.scopedSpaces.errorMessage(commandErrorCode(error)) };
        }
      },
    });
  };
  return <ScopedModerationLogView state={state} names={names} onRefresh={query.refresh} onNext={query.next}
    onVoid={onVoid} />;
}

function Id({ value }: { value: string }) {
  return <HubTooltip kind="description" content={value}><code dir="ltr" aria-label={value}>{value.slice(0, 8)}…{value.slice(-6)}</code></HubTooltip>;
}
function NamedId({ value, names }: { value: string; names: ReadonlyMap<string, string> }) {
  const name = names.get(value);
  return <>{name !== undefined && <><span dir="auto" data-user-text="">{name}</span> · </>}<Id value={value} /></>;
}
export function ScopedModerationLogView({ state, onRefresh, onNext, onVoid, names = NO_NAMES }: {
  state: ModerationLogState; onRefresh(): void; onNext(): void; onVoid?(lossOperationId: string): void;
  names?: ModerationLogNames;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.spaceAdmin.moderationLog;
  const page = state.phase === "ready" ? state.page : null;
  return <section data-scope="moderation-log" data-part="root" aria-label={text.title}
    className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-root"
  >
    <div data-scope="moderation-log" data-part="head"
      className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-head"
    >
      <h5 data-type="panel-title">{text.title}</h5>
      <HubButton size="sm" variant="ghost" disabled={state.pending} onClick={onRefresh}>{text.refresh}</HubButton>
    </div>
    <p data-type="caption">{text.description}</p>
    <div data-scope="moderation-log" data-part="viewport" tabIndex={0} role="region" aria-label={text.title}
      className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-viewport"
    >
    <p data-scope="moderation-log" data-part="status" role="status" aria-live="polite"
      className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-status"
    >
      {state.phase === "loading" ? text.loading : state.phase === "unavailable" ? text.unavailable :
        state.phase === "error" ? text.failed : page === null ? "" : text.count(page.rows.length)}
    </p>
    {state.phase === "loading" && <HubSkeleton shape="rect" />}
    {state.phase === "error" && <HubEmptyState kind="error" description={messages.scopedSpaces.errorMessage(state.errorCode)}
      actions={<HubButton size="sm" variant="secondary" onClick={onRefresh}>{messages.scopedSpaces.retry}</HubButton>} />}
    {page !== null && <>
      {page.rows.length === 0 && <HubEmptyState description={text.emptyPage} />}
      {page.rows.length > 0 && <ol data-scope="moderation-log" data-part="list"
        className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-list"
      >
        {page.rows.map((row) => <li key={row.operationId} data-scope="moderation-log" data-part="row" data-status={row.status}
          className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-row"
        >
          <div data-scope="moderation-log" data-part="row-head"
            className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-row-head"
          >
            <strong>{text.actions[row.action]}</strong>
            <span data-type="caption" data-scope="moderation-log" data-part="verdict"
              className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-verdict"
            >{text.statuses[row.status]}</span>
            {row.voidable && onVoid !== undefined && <HubButton size="sm" variant="ghost"
              onClick={() => onVoid(row.operationId)}>{text.void}</HubButton>}
          </div>
          <p><span dir="auto" data-user-text={row.actorDisplayName === null ? undefined : ""}>
            {row.actorDisplayName ?? text.account}</span> · <Id value={row.actorAccountId} /></p>
          <p data-type="caption">{text.authorTime}: {formatDateTime(row.createdAtMs, localeTag)}</p>
          {row.arrivedAfterRemoval && <p data-type="caption" data-scope="moderation-log" data-part="arrived-after-removal"
            className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-arrived-after-removal"
          >{messages.scopedSpaces.arrivedAfterRemoval}</p>}
          {row.reason !== null && <p data-type="caption">{text.reasons[row.reason]}</p>}
          {row.untilMs !== null && <p data-type="caption">{text.timedOutUntil(formatDateTime(row.untilMs, localeTag))}</p>}
          {row.joinMax !== null && row.joinPerMinutes !== null && <p data-type="caption">{text.joinGuardLine(row.joinMax, row.joinPerMinutes)}</p>}
          <dl data-scope="moderation-log" data-part="targets" data-type="caption"
            className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-targets"
          >
            {row.targetAccountId !== null && <><dt>{text.targetAccount}</dt><dd><NamedId value={row.targetAccountId} names={names.accounts} /></dd></>}
            {row.channelId !== null && <><dt>{text.channel}</dt><dd><NamedId value={row.channelId} names={names.channels} /></dd></>}
            {row.targetOperationId !== null && <><dt>{text.targetRecord}</dt><dd><Id value={row.targetOperationId} /></dd></>}
            {row.roleId !== null && <><dt>{text.role}</dt><dd><NamedId value={row.roleId} names={names.roles} /></dd></>}
            <dt>{text.record}</dt><dd><Id value={row.operationId} /></dd>
          </dl>
        </li>)}
      </ol>}
      {page.partial && <p data-scope="moderation-log" data-part="partial" data-type="caption"
        className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-partial"
      >{text.partial}</p>}
      {state.stale && <p data-scope="moderation-log" data-part="stale" data-type="caption"
        className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-stale"
      >{text.stale}</p>}
      <p data-type="caption">{text.captured}: {formatDateTime(page.capturedAtMs, localeTag)}</p>
      {page.nextCursor !== null && <div data-scope="moderation-log" data-part="next"
        className="hub-has-scope hub-scope-moderation-log hub-has-part hub-part-next"
      >
        <HubButton size="sm" variant="secondary" onClick={onNext} disabled={state.pending}>{text.next}</HubButton>
      </div>}
    </>}
    </div>
  </section>;
}
