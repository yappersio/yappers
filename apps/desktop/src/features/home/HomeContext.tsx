import { ArrowLeftRight, ArrowRight } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import {
  commandErrorCode,
  getRecentActivity,
  type ActivityItemSnapshot,
  type AppSnapshot,
  type ContactSnapshot,
  type DeviceListSnapshot,
} from "../../bridge/backend";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { useOwnedRetryFocus } from "../../shared/ui/focus/useOwnedRetryFocus";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { deviceDisplayName } from "../devices/deviceModel";
import { friendName, unnamedContactName } from "../people/personName";
import { formatActivityTime, groupRecentActivity } from "./homeModel";

/** Lines in the recent activity, each one person's alike deliveries. */
const MAX_ACTIVITY_LINES = 6;

/** The network panel from the canonical snapshot, for the shell's own column (0.0.1 test #138). */
export function NetworkPanel() {
  const ready = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot : null);
  if (ready === null || ready.account.state !== "ready") return null;
  return <HomeContext backend={ready.backend} devices={ready.account.devices}
    contacts={ready.account.contacts} />;
}

/**
 * The network panel: the `ContextCard` slot, then recent network activity (design-system 10.10).
 * Home's context column, and the shell's own column on a page without one (0.0.1 test #138).
 */
export function HomeContext({
  backend,
  devices,
  contacts,
}: {
  backend: AppSnapshot["backend"];
  devices: DeviceListSnapshot;
  contacts: ContactSnapshot[];
}) {
  const { messages, localeTag } = useI18n();
  const ContextCard = useDecor("ContextCard");
  const [activity, setActivity] = useState<
    { status: "loading" } | { status: "ready"; items: ActivityItemSnapshot[] } | { status: "error"; code: string }
  >({ status: "loading" });
  const [reading, setReading] = useState(false);
  const [nowMs] = useState(() => Date.now());
  const mounted = useRef(false);
  const generation = useRef(0);
  const readBusy = useRef(false);
  const retryFocus = useOwnedRetryFocus(() => document.getElementById("home-context-activity-title")
    ?.closest("section") ?? null, reading);

  const loadActivity = useCallback(async () => {
    if (!mounted.current || readBusy.current) return;
    readBusy.current = true;
    const request = ++generation.current;
    const current = () => mounted.current && request === generation.current;
    setReading(true);
    try {
      const response = await getRecentActivity();
      if (current()) setActivity({ status: "ready", items: response.items });
    } catch (error) {
      if (current()) setActivity({ status: "error", code: commandErrorCode(error) });
    } finally {
      if (current()) {
        readBusy.current = false;
        setReading(false);
      }
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    void loadActivity();
    return () => {
      mounted.current = false;
      generation.current += 1;
      readBusy.current = false;
    };
  }, [loadActivity]);

  function peerName(peerAccountId: string): string {
    const contact = contacts.find((candidate) => candidate.accountId === peerAccountId);
    return contact === undefined
      ? unnamedContactName({ accountId: peerAccountId, state: "pending" }, messages)
      : friendName(contact, messages);
  }

  return (
    <div data-scope="home-context" data-part="root"
      className="hub-has-scope hub-scope-home-context hub-has-part hub-part-root"
    >
      <ContextCard
        network={{
          network: backend.network.state,
          storageDegraded: backend.contentStorageDegraded,
        }}
        voiceLinks={null}
        devices={devices.items.map((device) => ({
          id: `${device.deviceId}:${device.deviceGeneration}`,
          label: deviceDisplayName(device, devices.items, messages.devices),
          state: device.status,
          local: device.isLocal,
        }))}
      />
      <section data-scope="home-context" data-part="activity" aria-labelledby="home-context-activity-title"
        aria-busy={reading}
        className="hub-has-scope hub-scope-home-context hub-has-part hub-part-activity"
      >
        <h3
          id="home-context-activity-title"
          tabIndex={-1}
          data-scope="home-context"
          data-part="activity-title"
          data-type="section-label"
          className="hub-has-scope hub-scope-home-context hub-has-part hub-part-activity-title"
        >
          {messages.home.recentActivityTitle}
        </h3>
        {activity.status === "loading" ? (
          <p data-type="caption">{messages.home.recentActivityLoading}</p>
        ) : activity.status === "error" ? (
          <div>
            <p data-type="caption" role="alert">
              {messages.home.recentActivityFailed(activity.code)}
            </p>
            <HubButton type="button" variant="ghost" size="sm" state={Boolean(reading) ? "busy" : "idle"}
              busyLabel={messages.common.loading}
              onClick={(event) => { retryFocus(event.currentTarget); void loadActivity(); }}
            >
              {messages.common.retry}
            </HubButton>
          </div>
        ) : activity.items.length === 0 ? (
          <HubEmptyState kind="no-activity" size="inline" description={messages.home.recentActivityEmpty} />
        ) : (
          <ul data-scope="home-context" data-part="activity-list"
            className="hub-has-scope hub-scope-home-context hub-has-part hub-part-activity-list"
          >
            {groupRecentActivity(activity.items, MAX_ACTIVITY_LINES).map((group) => (
              <li key={group.key} data-scope="home-context" data-part="activity-item"
                className="hub-has-scope hub-scope-home-context hub-has-part hub-part-activity-item"
              >
                <span data-scope="home-context" data-part="activity-direction" aria-hidden="true"
                  className={
                    "hub-has-scope " +
                    "hub-scope-home-context " +
                    "hub-has-part " +
                    "hub-part-activity-direction"
                  }
                >
                  {group.direction === "incoming" ? (
                    <ArrowLeftRight aria-hidden="true" size={16} />
                  ) : (
                    <ArrowRight aria-hidden="true" size={16} />
                  )}
                </span>
                <span data-scope="home-context" data-part="activity-peer" data-type="nav-item"
                  data-user-text=""
                  className={
                    "hub-has-scope " +
                    "hub-scope-home-context " +
                    "hub-has-part " +
                    "hub-part-activity-peer"
                  }
                >
                  {peerName(group.peerAccountId)}
                </span>
                <span data-scope="home-context" data-part="activity-time" data-type="meta"
                  className={
                    "hub-has-scope " +
                    "hub-scope-home-context " +
                    "hub-has-part " +
                    "hub-part-activity-time"
                  }
                >
                  <HubTooltip label={formatDateTime(group.latestMs, localeTag)} kind="description">
                    <time dateTime={new Date(group.latestMs).toISOString()}>
                      {formatActivityTime(group.latestMs, nowMs, localeTag)}
                    </time>
                  </HubTooltip>
                </span>
                <span data-scope="home-context" data-part="activity-state" data-type="caption" data-state={group.state}
                  className={
                    "hub-has-scope " +
                    "hub-scope-home-context " +
                    "hub-has-part " +
                    "hub-part-activity-state"
                  }
                >
                  {messages.home.activityState(group.state)}
                  {group.count > 1 && <span data-numeric="">{` \u00d7${group.count}`}</span>}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
