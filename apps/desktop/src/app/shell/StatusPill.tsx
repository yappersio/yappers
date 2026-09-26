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

import { useEffect, useRef } from "react";

import type { AppSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { coarseNetworkState } from "./GlobalStatusEdge";

type NetworkState = AppSnapshot["backend"]["network"]["state"];
type PillTone = "positive" | "pending" | "danger" | "warning";

const REFRESH_FAILED_KEY = "shell:refresh-failed";

export function StatusPill({ network, storageDegraded }: { network: NetworkState; storageDegraded: boolean }) {
  const { messages } = useI18n();
  const text = messages.shell.status;
  const refreshState = useCanonicalStore((state) => state.refreshState);
  const inspector = useUtilityStore((state) => state.inspector);
  const toggleInspector = useUtilityStore((state) => state.toggleInspector);
  const activityOpen = inspector.status === "open" && inspector.descriptor.kind === "network-activity";
  const refreshing = refreshState.kind === "refreshing";

  const failed = refreshState.kind === "error";
  const reported = useRef(false);
  useEffect(() => {
    if (!failed) {
      reported.current = false;
      return;
    }
    if (reported.current) return;
    reported.current = true;
    toast.show({ tone: "warning", title: text.refreshFailed, dedupeKey: REFRESH_FAILED_KEY, owner: "shell" });
  }, [failed, text.refreshFailed]);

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
    coarse.tone === "running" ? (storageDegraded ? "warning" : "positive") : coarse.tone === "pending" ? "pending" : "danger";
  const label = storageDegraded && coarse.tone === "running" ? text.storageLimited : words[network];
  const stack = [...new Set([...Object.values(words), text.storageLimited])];
  const pill = (
    <button
      type="button"
      data-scope="status-pill"
      data-part="root"
      data-tone={tone}
      data-quiet={tone === "positive" && !refreshing ? "" : undefined}
      aria-label={text.openActivity(refreshing ? `${label}, ${text.refreshing}` : label)}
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
    >
      <span data-scope="status-pill" data-part="indicator" aria-hidden="true">
        {refreshing ? <HubSpinner size={12} /> : <span data-scope="status-pill" data-part="dot" />}
      </span>
      <span data-scope="status-pill" data-part="label" data-type="meta" data-truncate="" aria-hidden="true">
        <span>{label}</span>
      </span>
    </button>
  );
  return (
    <span data-scope="status-pill" data-part="cell">
      <span data-scope="status-pill" data-part="sizer" aria-hidden="true">
        <span data-scope="status-pill" data-part="indicator" />
        <span data-scope="status-pill" data-part="label" data-type="meta">
          {stack.map((word) => (
            <span key={word} data-scope="status-pill" data-part="word">
              {word}
            </span>
          ))}
        </span>
      </span>
      <HubTooltip kind="description" content={text.storageLimitedDetail} disabled={!storageDegraded}>
        {pill}
      </HubTooltip>
    </span>
  );
}
