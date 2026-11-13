// Status pill (design-system 9.4): the coarse network state the snapshot
// reports (`coarseNetworkState`, unchanged) and the refresh state, nothing
// more. Ready shows a quiet dot labelled "Online" (a real backend state);
// starting, waiting, offline and failures show their words with the matching
// tone; a spinner runs while a snapshot refresh runs; degraded content
// storage turns the pill to a warning ("Storage limited") with the reason in
// its description tooltip. A failed refresh becomes a toast, never a notice
// above the routed view (8.1). Clicking opens the network activity inspector.
// The pill hugs its current word at the end of its cell; the cell keeps the
// width of the longest state through a hidden sizer that stacks every state
// word in one grid cell (8.1), so a state change moves nothing around it.
// An experience that opts into details (`ShellMetrics.statusDetail`, Relay's
// status line) also states this device's node id, the Space jump under way
// ("Jumping // TCR -> IST") and, during a call, how many of its links run
// direct and through a relay. Nothing else: no handshake or latency the app cannot show.

import { useEffect, useRef } from "react";
import { useStore } from "zustand";

import type { AppSnapshot } from "../../bridge/backend";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { scopedVoiceParticipantsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { useScopedVoiceStore } from "../../features/scopedSpaces/scopedVoiceStore";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { coarseNetworkState } from "./GlobalStatusEdge";
import { travelStatusStore, type TravelStatus } from "./spaceTravel";
import { useDeviceRevocation } from "../../features/devices/deviceRevocationState";

type NetworkState = AppSnapshot["backend"]["network"]["state"];
type PillTone = "positive" | "pending" | "danger" | "warning";

const REFRESH_FAILED_KEY = "shell:refresh-failed";
/** How long a failed status refresh must last before the shell says so. */
const REFRESH_FAILED_GRACE_MS = 5_000;

/** A node id as a status line prints it: its first eight characters in two groups ("7F3A\u00b79C21"). */
export function nodeLabel(deviceId: string): string {
  const head = deviceId.slice(0, 8).toUpperCase();
  return head.length > 4 ? `${head.slice(0, 4)}\u00b7${head.slice(4)}` : head;
}

/** The connected links of a call by path; links whose path is unknown are left out. */
function callPaths(participants: readonly ScopedVoiceParticipant[]): { direct: number; relayed: number } {
  let direct = 0;
  let relayed = 0;
  for (const participant of participants) {
    if (participant.link?.state !== "connected") continue;
    if (participant.link.path === "direct") direct += 1;
    else if (participant.link.path === "relayed") relayed += 1;
  }
  return { direct, relayed };
}

/** One detail of a detailed status line: as printed, and as read out. */
export interface StatusDetail {
  shown: string;
  spoken: string;
}

/** What a detailed status line may state: each `null` when the app does not know it. */
export interface StatusFacts {
  deviceId: string | null;
  travel: TravelStatus | null;
  /** The participants of this device's call. */
  call: readonly ScopedVoiceParticipant[] | null;
}

/** The details after the network state: the node id, then the jump under way or the call's paths (pure). */
export function statusDetails(text: MessageCatalog["shell"]["status"], facts: StatusFacts): StatusDetail[] {
  const details: StatusDetail[] = [];
  const said = (shown: string, spoken = shown) => details.push({ shown, spoken });
  if (facts.deviceId !== null) said(text.node(nodeLabel(facts.deviceId)));
  if (facts.travel !== null) {
    const { from, to } = facts.travel;
    said(text.jumping(from, to), text.jumpingSpoken(from, to));
  } else if (facts.call !== null) {
    const paths = callPaths(facts.call);
    if (paths.direct + paths.relayed > 0) said(text.paths(paths.direct, paths.relayed));
  }
  return details;
}

/** The details a detailed status line states after the network state. */
function useStatusDetails(enabled: boolean): StatusDetail[] {
  const { messages } = useI18n();
  const text = messages.shell.status;
  const account = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account
      : null,
  );
  const travel = useStore(travelStatusStore, (state) => state.travel);
  const channel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  const callKey = channel === null ? "" : scopedVoiceParticipantsKey(channel.spaceId, channel.channelId);
  const call = useScopedSpaceQuery(account?.accountId ?? "", callKey);
  if (!enabled) return [];
  return statusDetails(text, {
    deviceId: account?.deviceId ?? null,
    travel,
    call: call?.kind === "voiceParticipants" ? call.participants : null,
  });
}

export function StatusPill({
  network,
  storageDegraded,
  detail,
  hideHealthy = false,
}: {
  network: NetworkState;
  storageDegraded: boolean;
  /** Whether the experience's status line states its details (`ShellMetrics.statusDetail`). */
  detail: boolean;
  /** The main shell omits the redundant healthy state while retaining every warning/error state. */
  hideHealthy?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.shell.status;
  const details = useStatusDetails(detail);
  const mailboxRecovery = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.mailboxRecovery ?? null
      : null,
  );
  const mailboxLabel = mailboxRecovery === null ? null : mailboxRecovery.retrying
    ? messages.recovery.mailboxRecoveryRetrying
    : mailboxRecovery.reason === "mailbox_unavailable"
      ? messages.recovery.mailboxRecoveryIncomplete
      : messages.recovery.restoreIncomplete;
  const revoked = useDeviceRevocation()?.revoked === true;
  const shownDetails = revoked || mailboxRecovery !== null ? [] : details;
  const showMailboxRecovery = mailboxRecovery !== null && !revoked;
  const refreshState = useCanonicalStore((state) => state.refreshState);
  const inspector = useUtilityStore((state) => state.inspector);
  const toggleInspector = useUtilityStore((state) => state.toggleInspector);
  const activityOpen = inspector.status === "open" && inspector.descriptor.kind === "network-activity";
  const refreshing = refreshState.kind === "refreshing";

  const failed = refreshState.kind === "error";
  const reported = useRef(false);
  const failureToast = useRef<ReturnType<typeof toast.show> | null>(null);
  useEffect(() => {
    if (revoked && failureToast.current !== null) {
      toast.dismiss(failureToast.current);
      failureToast.current = null;
    }
    if (!failed || revoked) {
      reported.current = false;
      return;
    }
    if (reported.current) return;
    // A refresh that fails once while the network settles (right after a device is approved,
    // say) usually succeeds on the next: say so only when the failure outlasts a moment.
    const timer = setTimeout(() => {
      reported.current = true;
      failureToast.current = toast.show({ tone: "warning", title: text.refreshFailed, dedupeKey: REFRESH_FAILED_KEY, owner: "shell" });
    }, REFRESH_FAILED_GRACE_MS);
    return () => clearTimeout(timer);
  }, [failed, revoked, text.refreshFailed]);

  const coarse = coarseNetworkState(network);
  const words: Record<NetworkState, string> = {
    ready: text.online,
    starting: text.starting,
    waiting_for_account: text.waiting,
    unconfigured: text.notConfigured,
    error: text.networkError,
    stopped: text.offline,
  };
  const tone: PillTone =
    revoked ? "danger" : mailboxRecovery !== null ? "warning" : coarse.tone === "running" ? (storageDegraded ? "warning" : "positive") : coarse.tone === "pending" ? "pending" : "danger";
  const label = revoked ? messages.devices.thisDeviceRevokedShort : mailboxLabel ?? (storageDegraded && coarse.tone === "running" ? text.storageLimited : words[network]);
  const stack = [...new Set([...Object.values(words), messages.recovery.mailboxRecoveryRetrying, messages.recovery.mailboxRecoveryIncomplete, messages.recovery.restoreIncomplete, text.storageLimited, messages.devices.thisDeviceRevokedShort])];
  const spoken = [label, ...shownDetails.map((part) => part.spoken)].join(", ");
  if (hideHealthy && tone === "positive") return null;
  const pill = (
    <button
      type="button"
      data-scope="status-pill"
      data-part="root"
      data-mailbox-recovery={showMailboxRecovery ? "" : undefined}
      data-tone={tone}
      data-quiet={tone === "positive" && !refreshing ? "" : undefined}
      aria-label={text.openActivity(refreshing ? `${spoken}, ${text.refreshing}` : spoken)}
      aria-expanded={activityOpen}
      aria-controls={activityOpen ? "activity-sidebar" : undefined}
      aria-busy={refreshing || undefined}
      data-focus-origin="activity-trigger"
      onClick={() =>
        void toggleInspector({
          kind: "network-activity",
          target: { scope: "recent" },
          origin: "activity-trigger",
        })
      }
      className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-root"
    >
      <span data-scope="status-pill" data-part="indicator" aria-hidden="true"
        className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-indicator"
      >
        {refreshing ? <HubSpinner size={12} /> : <span data-scope="status-pill" data-part="dot"
          className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-dot"
        />}
      </span>
      <span data-scope="status-pill" data-part="label" data-type="meta" data-truncate={showMailboxRecovery ? undefined : ""} aria-hidden="true"
        className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-label"
      >
        <span>{label}</span>
      </span>
      {shownDetails.map((part) => (
        <span key={part.shown} data-scope="status-pill" data-part="detail" aria-hidden="true"
          className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-detail"
        >
          <span data-scope="status-pill" data-part="separator"
            className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-separator"
          >
            {"//"}
          </span>
          {part.shown}
        </span>
      ))}
    </button>
  );
  return (
    <span data-scope="status-pill" data-part="cell"
      data-mailbox-recovery={showMailboxRecovery ? "" : undefined}
      className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-cell"
    >
      <span data-scope="status-pill" data-part="sizer" aria-hidden="true"
        data-mailbox-recovery={showMailboxRecovery ? "" : undefined}
        className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-sizer"
      >
        <span data-scope="status-pill" data-part="indicator"
          className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-indicator"
        />
        <span data-scope="status-pill" data-part="label" data-type="meta"
          className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-label"
        >
          {stack.map((word) => (
            <span key={word} data-scope="status-pill" data-part="word"
              className="hub-has-scope hub-scope-status-pill hub-has-part hub-part-word"
            >
              {word}
            </span>
          ))}
        </span>
      </span>
      <HubTooltip kind="description" content={revoked ? messages.devices.thisDeviceRevokedDetail : text.storageLimitedDetail} disabled={!storageDegraded && !revoked}>
        {pill}
      </HubTooltip>
    </span>
  );
}
