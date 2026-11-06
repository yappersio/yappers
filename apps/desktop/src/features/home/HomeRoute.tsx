import { ArrowLeftRight, ArrowRight, PenLine, UserPlus } from "lucide-react";
import { memo, useCallback, useEffect, useRef, useState } from "react";

import { ContextSlot } from "../../app/shell/RegionSlots";
import { useHomePlace, type PlaceRef } from "../../state/appearance/spaceArtStore";
import { isCatalogImageId } from "../../shared/ui/art/catalogModel";
import {
  commandErrorCode,
  getRecentActivity,
  type ActivityItemSnapshot,
  type AppSnapshot,
  type ContactSnapshot,
  type DeviceListSnapshot,
  type ProfileSnapshot,
} from "../../bridge/backend";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { friendName, unnamedContactName } from "../people/personName";
import { useDecor } from "../../shared/theme/decorSlots";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useOwnedRetryFocus } from "../../shared/ui/focus/useOwnedRetryFocus";
import { useUtilityStore } from "../../state/utility/utilityStore";
import type { RefreshState } from "../../state/canonical/canonicalStore";
import { deviceDisplayName } from "../devices/deviceModel";
import { FriendCodeCard } from "../people/FriendCodeCard";
import { HomeAttention } from "./HomeAttention";
import { HomeDevices } from "./HomeDevices";
import { HomeNav } from "./HomeNav";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import "../../mobile/MobileLanding.css";
import { MobileHome } from "../../mobile/MobileHome";
import { HomePanel } from "./HomePanel";
import { HomeRecent } from "./HomeRecent";
import { deriveHomeAttention, formatActivityTime, groupRecentActivity } from "./homeModel";

/** Lines in Home's recent activity, each one person's alike deliveries. */
const MAX_ACTIVITY_LINES = 6;

/** The local time of day, for the hero's greeting (design-system 10.10). */
type GreetingPeriod = "morning" | "afternoon" | "evening" | "night";

function greetingPeriod(hour: number): GreetingPeriod {
  if (hour < 5) return "night";
  if (hour < 12) return "morning";
  if (hour < 18) return "afternoon";
  if (hour < 22) return "evening";
  return "night";
}

/**
 * Home (design-system 9.6, 10.10; recomposed in THEME2): the nav column's
 * Spaces and People lists (`HomeNav`); on the stage, the hero -- your place
 * as the look draws it, with the greeting, your status and Edit profile --
 * and under it one row of panels: your friend code, what needs you and your
 * devices; the context column's `ContextCard` slot followed by recent
 * network activity. The hero carries only the greeting and one action, so no
 * look ever clips or crowds it; the code has its own panel. Memoised: a snapshot revision that
 * changes none of its props (structurally shared) does not re-render Home.
 */
export const HomeRoute = memo(function HomeRoute({
  accountId,
  profile,
  contacts,
  devices,
  backend,
  refreshState,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  contacts: ContactSnapshot[];
  devices: DeviceListSnapshot;
  backend: AppSnapshot["backend"];
  refreshState: RefreshState;
}) {
  const { messages } = useI18n();
  const text = messages.home;
  const mobile = isMobileRuntime();
  const HomeHero = useDecor("HomeHero");
  const homePlace = useHomePlace();
  // The greeting card shows the user's own banner (test 0.0.1 #34), else the look's Home place.
  const place: PlaceRef = isCatalogImageId(profile?.banner) ? { kind: "catalog", id: profile.banner } : homePlace;
  const openModal = useUtilityStore((state) => state.openModal);
  const [period] = useState(() => greetingPeriod(new Date().getHours()));

  const pendingCount = contacts.filter((contact) => contact.state === "pending").length;
  const attention = deriveHomeAttention({
    pendingContacts: pendingCount,
    contentStorageDegraded: backend.contentStorageDegraded,
    networkState: backend.network.state,
    refreshState,
  });
  const editProfile = () =>
    void openModal({ kind: "profile-edit", target: { accountId }, origin: "profile-trigger" });

  if (mobile) return <MobileHome key={accountId} accountId={accountId} profile={profile} contacts={contacts} backend={backend} refreshState={refreshState} />;

  return (
    <>
      <HomeNav accountId={accountId} contacts={contacts} />
      <section data-scope="home" data-part="root" aria-labelledby="home-title"
        className="hub-has-scope hub-scope-home hub-has-part hub-part-root"
      >
        <h1
          id="home-title"
          tabIndex={-1}
          data-stage-heading=""
          className="hub-visually-hidden"
        >
          {text.title}
        </h1>
        <HomeHero place={place} profile={profile === null ? null : {
          accountId,
          displayName: profile.displayName,
          status: profile.status,
        }}>
          <div data-scope="home-hero" data-part="identity"
            className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-identity"
          >
            {profile === null ? (
              <p data-scope="home-hero" data-part="greeting" data-type="page-title"
                className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-greeting"
              >
                {text.setUpProfileTitle}
              </p>
            ) : (
              <>
                <p data-scope="home-hero" data-part="greeting" data-type="page-title"
                  className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-greeting"
                >
                  <span data-scope="home-hero" data-part="greeting-lead"
                    className={
                      "hub-has-scope " +
                      "hub-scope-home-hero " +
                      "hub-has-part " +
                      "hub-part-greeting-lead"
                    }
                  >
                    {text.greetingLead(period)}
                  </span>{" "}
                  <span
                    data-scope="home-hero"
                    data-part="greeting-name"
                    data-user-text=""
                    className={
                      "hub-has-scope " +
                      "hub-scope-home-hero " +
                      "hub-has-part " +
                      "hub-part-greeting-name"
                    }
                  >
                    {profile.displayName}
                  </span>
                </p>
                {profile.status !== null && profile.status.length > 0 && (
                  <p
                    data-scope="home-hero"
                    data-part="status"
                    data-type="body"
                    dir="auto"
                    data-user-text=""
                    className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-status"
                  >
                    {profile.status}
                  </p>
                )}
              </>
            )}
          </div>
          <div data-scope="home-hero" data-part="actions"
            className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-actions"
          >
            {isMobileRuntime() ? <HubIconButton label={messages.profile.editProfile} icon={<PenLine size={20} aria-hidden="true" />}
              data-focus-origin="profile-trigger" onClick={editProfile} /> : <HubButton
              type="button"
              variant={profile === null ? "primary" : "secondary"}
              size="sm"
              icon={<PenLine aria-hidden="true" size={14} />}
              data-focus-origin="profile-trigger"
              onClick={editProfile}
            >
              {messages.profile.editProfile}
            </HubButton>}
          </div>
        </HomeHero>
        {/* Needs attention leads the row (owner 2026-09-29: the call, requests and unread Spaces
            come first); with something to show it takes the whole row (styles/features/home.css). */}
        <div data-scope="home" data-part="panels"
          className="hub-has-scope hub-scope-home hub-has-part hub-part-panels"
        >
          <HomeAttention accountId={accountId} items={attention}
            requests={contacts.filter((contact) => contact.state === "pending" && contact.canAccept)} />
          <HomeRecent accountId={accountId} />
          <HomePanel
            id="home-code-title"
            panel="code"
            icon={<UserPlus size={16} />}
            title={messages.shortCodes.friendCodeTitle}
          >
            {/* The short friend code (plan slice FF1) is the way to add friends: Copy,
             * Show QR and Change code, exactly as on People's own nav. */}
            <FriendCodeCard accountId={accountId} showTitle={false} />
          </HomePanel>
          <HomeDevices accountId={accountId} devices={devices} />
        </div>
      </section>
      <ContextSlot title={text.contextTitle}>
        <HomeContext backend={backend} devices={devices} contacts={contacts} />
      </ContextSlot>
    </>
  );
});

/** The context column: the `ContextCard` slot, then recent network activity (design-system 10.10). */
function HomeContext({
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
            <HubButton type="button" variant="quiet" size="compact" busy={reading}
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
