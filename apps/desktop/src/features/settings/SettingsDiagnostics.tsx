import { Copy, RefreshCw, Save, Share2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { formatBytes, formatNumber } from "../../i18n/format";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useSingleFlight } from "../../shared/hooks/singleFlight";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton, HubIconButton, type HubButtonState } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { SCOPED_SPACE_LIST_KEY } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "../scopedSpaces/scopedSpaceQueryStore";
import { useCopyAction } from "../shortCodes/ShortCodeCard";
import {
  diagnosticsReport,
  readDiagnostics,
  relayFacts,
  shortId,
  syncFailureTotal,
  unresolvedRoutes,
  type DiagnosticsSnapshot,
} from "./diagnosticsModel";
import type { AttachmentTransferDiagnostic } from "../../bridge/diagnosticsBridge";
import { runSaveLogs, saveLogsNotice } from "./saveLogs";
import { SettingsGroup, SettingsResult, SettingsRow } from "./SettingsPage";

const NO_SPACES: readonly string[] = [];

/**
 * Settings > About's diagnostics (X1): reads the build, the relays, the live
 * paths and the network and sync diagnostics when the page opens, shows the
 * facts a bug report needs, and copies them as a plain-text report
 * (`diagnosticsReport`). Refresh reads again, and so does Copy diagnostics, so
 * the report is never older than the click. A part that cannot be read says so
 * and leaves the others alone. Save logs (T26) writes the same report and the
 * desktop's recent log to a file the user picks (`saveLogs.ts`): one save at a
 * time, and a toast names the file or says why it failed.
 */
export function SettingsDiagnostics() {
  const { messages } = useI18n();
  const accountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : "",
  );
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const spaceKey =
    list?.kind === "spaceList" ? list.spaces.map((space) => space.spaceId).join(",") : "";
  const spaceIds = useMemo(() => (spaceKey === "" ? NO_SPACES : spaceKey.split(",")), [spaceKey]);
  const [snapshot, setSnapshot] = useState<DiagnosticsSnapshot | null>(null);
  const [reading, setReading] = useState(false);
  const generation = useRef(0);
  const copyAction = useCopyAction(messages.diagnostics.copied);

  const read = useCallback(async (): Promise<DiagnosticsSnapshot> => {
    const mine = ++generation.current;
    setReading(true);
    const next = await readDiagnostics(spaceIds);
    if (generation.current === mine) {
      setSnapshot(next);
      setReading(false);
    }
    return next;
  }, [spaceIds]);

  useEffect(() => {
    void read();
    return () => {
      generation.current += 1;
    };
  }, [read]);

  // A second press while the dialog is open or the file is being written does nothing.
  const [saveState, setSaveState] = useState<HubButtonState>("idle");
  const saveLogs = useSingleFlight(
    useCallback(async () => {
      setSaveState("busy");
      try {
        const result = await runSaveLogs(async () => diagnosticsReport(await read()));
        const notice = saveLogsNotice(result, messages.diagnostics);
        if (notice !== null) toast.show(notice);
      } finally {
        setSaveState("idle");
      }
    }, [messages.diagnostics, read]),
  );

  return (
    <DiagnosticsView
      snapshot={snapshot}
      reading={reading}
      copyState={copyAction.state}
      saveState={saveState}
      onRefresh={() => void read()}
      onCopy={() => copyAction.copy(async () => diagnosticsReport(await read()))}
      onSaveLogs={() => void saveLogs()}
    />
  );
}

/** The value cell of a diagnostics row. */
function Value({ children }: { children: ReactNode }) {
  return (
    <span data-type="body" data-numeric="">
      {children}
    </span>
  );
}

/** Detailed failure codes stay in the copied report. */
function Unreadable() {
  const text = useI18n().messages.diagnostics;
  return (
    <SettingsRow label={text.unavailableLabel}>
      <Value>{text.unavailableValue}</Value>
    </SettingsRow>
  );
}

/** The diagnostics as one reading gave them; see {@link SettingsDiagnostics}. */
export function DiagnosticsView({
  snapshot,
  reading,
  copyState,
  saveState,
  onRefresh,
  onCopy,
  onSaveLogs,
}: {
  /** `null` until the first reading arrives. */
  snapshot: DiagnosticsSnapshot | null;
  reading: boolean;
  copyState: HubButtonState;
  /** Save logs: busy while the dialog is open and the file is written. */
  saveState: HubButtonState;
  onRefresh(): void;
  onCopy(): void;
  onSaveLogs(): void;
}) {
  const { messages } = useI18n();
  const text = messages.diagnostics;
  // #58: a phone has no file picker to save into; the same logs go out through the share sheet.
  const share = isMobileRuntime();
  return (
    <>
      <SettingsGroup title={text.title} description={text.description}>
        <SettingsRow label={text.reportLabel} description={text.reportHint} wide>
          <div data-scope="settings-page" data-part="actions"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-actions"
          >
            <HubButton
              type="button"
              variant="primary"
              size="sm"
              icon={<Copy aria-hidden="true" size={14} />}
              state={copyState}
              doneLabel={text.copied}
              onClick={onCopy}
            >
              {text.copy}
            </HubButton>
            <HubIconButton
              type="button"
              size="sm"
              label={text.refresh}
              icon={<RefreshCw aria-hidden="true" size={14} />}
              disabled={reading}
              onClick={onRefresh}
            />
          </div>
        </SettingsRow>
        <SettingsRow label={text.logsLabel} description={share ? text.shareLogsHint : text.logsHint} wide>
          <div data-scope="settings-page" data-part="actions"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-actions"
          >
            <HubButton
              type="button"
              variant="secondary"
              size="sm"
              icon={share ? <Share2 aria-hidden="true" size={14} /> : <Save aria-hidden="true" size={14} />}
              state={saveState}
              onClick={onSaveLogs}
            >
              {share ? text.shareLogs : text.saveLogs}
            </HubButton>
          </div>
        </SettingsRow>
      </SettingsGroup>
      {copyState === "failed" && <SettingsResult tone="error">{text.copyFailed}</SettingsResult>}
      {snapshot === null ? (
        <p role="status" data-scope="settings-page" data-part="loading"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-loading"
        >
          <HubSpinner size={16} />
          {text.loading}
        </p>
      ) : (
        <>
          <BuildGroup snapshot={snapshot} />
          <NetworkGroup snapshot={snapshot} />
          <SyncGroup snapshot={snapshot} />
          <HealthGroup snapshot={snapshot} />
        </>
      )}
    </>
  );
}

function BuildGroup({ snapshot }: { snapshot: DiagnosticsSnapshot }) {
  const text = useI18n().messages.diagnostics;
  const build = snapshot.build;
  return (
    <SettingsGroup title={text.buildTitle}>
      <SettingsRow label={text.version}>
        <Value>{snapshot.appVersion}</Value>
      </SettingsRow>
      {build.kind === "ready" ? (
        <>
          <SettingsRow label={text.build}>
            <Value>
              {text.buildValue(
                shortId(build.value.sourceSha),
                build.value.profile,
                build.value.worktreeState === "dirty",
              )}
            </Value>
          </SettingsRow>
          <SettingsRow label={text.frontend}>
            <Value>{shortId(build.value.frontendDistSha256)}</Value>
          </SettingsRow>
        </>
      ) : (
        <Unreadable />
      )}
    </SettingsGroup>
  );
}

function NetworkGroup({ snapshot }: { snapshot: DiagnosticsSnapshot }) {
  const text = useI18n().messages.diagnostics;
  const { relay, network, paths } = snapshot;
  const facts = relay.kind === "ready" ? relayFacts(relay.value) : null;
  return (
    <SettingsGroup title={text.networkTitle}>
      {relay.kind === "unavailable" && <Unreadable />}
      {facts !== null && (
        <>
          <SettingsRow label={text.relays}>
            <Value>{facts.choice === "custom" ? text.relaysCustom : text.relaysDefault}</Value>
          </SettingsRow>
          <SettingsRow label={text.homeRelay}>
            <Value>{facts.home ?? text.homeRelayNone}</Value>
          </SettingsRow>
          <SettingsRow label={text.relayConnection}>
            <Value>{text.connection(facts.connection)}</Value>
          </SettingsRow>
        </>
      )}
      <SettingsRow label={text.livePaths} description={text.pathsNote(paths.spaces, paths.unread)} wide>
        <Value>{text.paths(paths.direct, paths.relayed, paths.unknown)}</Value>
      </SettingsRow>
      {network.kind === "ready" && (network.value.attachmentTransfers ?? []).length > 0 && (
        <AttachmentTransfersTable transfers={network.value.attachmentTransfers ?? []} />
      )}
      {network.kind === "unavailable" && <Unreadable />}
      {network.kind === "ready" && network.value.routes !== null && (
        <SettingsRow label={text.unresolvedRoutes}>
          <Value>{unresolvedRoutes(network.value.routes)}</Value>
        </SettingsRow>
      )}
      {network.kind === "ready" && network.value.networkFailure !== null && (
        <SettingsRow label={text.networkProblem} wide>
          <Value>{text.networkFailed}</Value>
        </SettingsRow>
      )}
    </SettingsGroup>
  );
}

function AttachmentTransfersTable({ transfers }: { transfers: readonly AttachmentTransferDiagnostic[] }) {
  const { messages, localeTag } = useI18n();
  const text = messages.diagnostics;
  const transport = (code: string): string =>
    Object.hasOwn(text.attachmentTransport, code)
      ? text.attachmentTransport[code as keyof typeof text.attachmentTransport]
      : text.attachmentTransport.unknown;
  return (
    <div data-scope="settings-page" data-part="transfers"
      className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-transfers"
    >
      <span data-type="section-label">{text.attachmentTransfersTitle}</span>
      <div data-scope="settings-page" data-part="transfers-scroll"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-transfers-scroll"
      >
        <table>
          <thead>
            <tr>
              <th scope="col">{text.attachmentTransferBytes}</th>
              <th scope="col">{text.attachmentTransferTime}</th>
              <th scope="col">{text.attachmentTransferRanges}</th>
              <th scope="col">{text.attachmentTransferHolders}</th>
              <th scope="col">{text.attachmentTransferTransport}</th>
              <th scope="col">{text.attachmentTransferRetries}</th>
              <th scope="col">{text.attachmentTransferStalls}</th>
              <th scope="col">{text.attachmentTransferRtt}</th>
            </tr>
          </thead>
          <tbody>
            {transfers.map((transfer, index) => (
              <tr key={`${transfer.elapsedMs}:${index}`}>
                <td data-numeric="">{formatBytes(transfer.bytes, localeTag, messages.common.units)}</td>
                <td data-numeric="">{text.attachmentTransferMs(formatNumber(transfer.elapsedMs, localeTag, 0))}</td>
                <td data-numeric="">{formatNumber(transfer.ranges, localeTag, 0)}</td>
                <td data-numeric="">{formatNumber(transfer.holders, localeTag, 0)}</td>
                <td>{transport(transfer.transport)}</td>
                <td data-numeric="">{formatNumber(transfer.retries, localeTag, 0)}</td>
                <td data-numeric="">{formatNumber(transfer.stalls, localeTag, 0)}</td>
                <td data-numeric="">{transfer.rttMs === null
                  ? text.attachmentTransferNone
                  : text.attachmentTransferMs(formatNumber(transfer.rttMs, localeTag, 0))}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

function SyncGroup({ snapshot }: { snapshot: DiagnosticsSnapshot }) {
  const text = useI18n().messages.diagnostics;
  const sync = snapshot.sync;
  let rows: ReactNode;
  if (sync.kind === "unavailable") {
    rows = <Unreadable />;
  } else if (sync.value === null) {
    rows = (
      <SettingsRow label={text.syncLast}>
        <Value>{text.syncNever}</Value>
      </SettingsRow>
    );
  } else {
    const { report, trigger } = sync.value;
    const failures = syncFailureTotal(report);
    rows = (
      <>
        <SettingsRow label={text.syncLast}>
          <Value>{text.syncTrigger(trigger)}</Value>
        </SettingsRow>
        <SettingsRow label={text.syncRoutes} wide>
          <Value>
            {text.syncRoutesValue(
              report.routesConsidered,
              report.succeeded,
              report.deferred,
              report.failed,
            )}
          </Value>
        </SettingsRow>
        <SettingsRow label={text.syncDocuments}>
          <Value>{report.documentsProcessed}</Value>
        </SettingsRow>
        <SettingsRow label={text.syncFailures}>
          <Value>{failures === 0 ? text.syncFailuresNone : failures}</Value>
        </SettingsRow>
        {report.skippedContacts > 0 && (
          <SettingsRow label={text.syncSkippedContacts}>
            <Value>{report.skippedContacts}</Value>
          </SettingsRow>
        )}
        {report.lastPeerGovernanceFailure !== null && (
          <SettingsRow label={text.syncLastGovernanceFailure}>
            <Value>{text.syncFailed}</Value>
          </SettingsRow>
        )}
        {report.lastDeviceSyncFailure !== null && (
          <SettingsRow label={text.syncLastFailure}>
            <Value>{text.syncFailed}</Value>
          </SettingsRow>
        )}
      </>
    );
  }
  return <SettingsGroup title={text.syncTitle}>{rows}</SettingsGroup>;
}

/** R-STORE-8: what the store's checks found, the storage limit and the stopped services. */
function HealthGroup({ snapshot }: { snapshot: DiagnosticsSnapshot }) {
  const text = useI18n().messages.diagnostics;
  const health = snapshot.health;
  if (health.kind === "unavailable") {
    return (
      <SettingsGroup title={text.healthTitle}>
        <Unreadable />
      </SettingsGroup>
    );
  }
  const { store, subsystems } = health.value;
  const stopped = subsystems.filter((subsystem) => !subsystem.retrying);
  const names = stopped.map(({ subsystem }) => Object.hasOwn(text.services, subsystem)
    ? text.services[subsystem as keyof typeof text.services] : text.serviceUnknown);
  return (
    <SettingsGroup title={text.healthTitle}>
      {store === null ? (
        <Unreadable />
      ) : (
        <>
          <SettingsRow label={text.healthData}>
            <Value>
              {text.healthDataValue(
                store.tables.filter((table) => table.state === "degraded").length,
                store.tables.filter((table) => table.state === "repaired").length,
                !store.deferredAuditsDone,
              )}
            </Value>
          </SettingsRow>
          <SettingsRow label={text.healthStorage}>
            <Value>{store.storage.full ? text.healthStorageFull : text.healthStorageOk}</Value>
          </SettingsRow>
        </>
      )}
      <SettingsRow label={text.healthStopped}>
        <Value>
          {stopped.length === 0
            ? text.healthStoppedNone
            : names.join(", ")}
        </Value>
      </SettingsRow>
    </SettingsGroup>
  );
}
