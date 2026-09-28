import { ArrowLeftRight, ArrowRight } from "lucide-react";
import { useEffect, useState } from "react";

import { ContextSlot } from "../../app/shell/RegionSlots";
import { homePlace } from "../../app/shell/spaceTravel";
import {
  commandErrorCode,
  getRecentActivity,
  prepareFriendInvite,
  type ActivityItemSnapshot,
  type AppSnapshot,
  type ContactSnapshot,
  type DeviceListSnapshot,
  type ProfileSnapshot,
} from "../../bridge/backend";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { useDecor } from "../../shared/theme/decorSlots";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import type { RefreshState } from "../../state/canonical/canonicalStore";
import { FriendCodeCard } from "../people/FriendCodeCard";
import { HomeAttention } from "./HomeAttention";
import { HomeDevices } from "./HomeDevices";
import { HomeNav } from "./HomeNav";
import { deriveHomeAttention } from "./homeModel";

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
 * Home (design-system 9.6, 10.10): the nav column's Spaces and People lists
 * (`HomeNav`), the hero place with your identity and quick actions, the
 * fixed-height Attention card, "Your devices", and the context column's
 * `ContextCard` slot followed by recent network activity.
 */
export function HomeRoute({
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
  const HomeHero = useDecor("HomeHero");
  const openModal = useUtilityStore((state) => state.openModal);
  const acceptSnapshot = useCanonicalStore((state) => state.acceptSnapshot);
  const friendInvite = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.friendInvite
      : null,
  );
  const [period] = useState(() => greetingPeriod(new Date().getHours()));
  const [preparingInvite, setPreparingInvite] = useState(false);

  const pendingCount = contacts.filter((contact) => contact.state === "pending").length;
  const attention = deriveHomeAttention({
    pendingContacts: pendingCount,
    contentStorageDegraded: backend.contentStorageDegraded,
    networkState: backend.network.state,
    refreshState,
  });

  async function prepareInvite() {
    if (preparingInvite) return;
    setPreparingInvite(true);
    try {
      acceptSnapshot(await prepareFriendInvite());
    } finally {
      setPreparingInvite(false);
    }
  }

  return (
    <>
      <HomeNav accountId={accountId} contacts={contacts} />
      <section data-scope="home" data-part="root" aria-labelledby="home-title">
        <h1
          id="home-title"
          tabIndex={-1}
          data-stage-heading=""
          className="hub-visually-hidden"
        >
          {text.title}
        </h1>
        <div data-scope="home" data-part="hero-row">
          <HomeHero place={homePlace()} profile={profile === null ? null : {
            accountId,
            displayName: profile.displayName,
            status: profile.status,
          }}>
            {profile === null ? (
              <div data-scope="home-hero" data-part="setup">
                <p data-scope="home-hero" data-part="greeting">{text.setUpProfileTitle}</p>
                <HubButton
                  type="button"
                  variant="primary"
                  size="sm"
                  data-focus-origin="profile-trigger"
                  onClick={() =>
                    void openModal({ kind: "profile-edit", target: { accountId }, origin: "profile-trigger" })
                  }
                >
                  {messages.profile.editProfile}
                </HubButton>
              </div>
            ) : (
              <div data-scope="home-hero" data-part="details">
                <p data-scope="home-hero" data-part="greeting">
                  {text.greeting(period, profile.displayName)}
                </p>
                {profile.status !== null && profile.status.length > 0 && (
                  <p data-scope="home-hero" data-part="status" dir="auto" lang={userTextLang(profile.status)}>
                    {profile.status}
                  </p>
                )}
                {/* The short friend code (plan slice FF1) is the way to add friends: Copy,
                 * Show QR and Change code, exactly as on People's own nav (`FriendCodeCard`).
                 * The long `hubfriend2:` ticket below is only its fallback, quiet and never
                 * the hero's main invite affordance. */}
                <FriendCodeCard accountId={accountId} />
                <div data-scope="home-hero" data-part="actions">
                  <div data-scope="home-hero" data-part="invite-fallback" aria-label={messages.people.friendInvite}>
                    {friendInvite === null ? (
                      <HubButton
                        type="button"
                        variant="quiet"
                        size="sm"
                        busy={preparingInvite}
                        onClick={() => void prepareInvite()}
                      >
                        {messages.people.prepareFriendInvite}
                      </HubButton>
                    ) : (
                      <>
                        <HubCopyField
                          value={friendInvite}
                          label={messages.people.friendInvite}
                          copyLabel={messages.ui.copyField.copy}
                          copiedLabel={messages.ui.copyField.copied}
                          failedLabel={messages.ui.copyField.failed}
                          format="middle"
                        />
                        <HubButton
                          type="button"
                          variant="quiet"
                          size="sm"
                          data-focus-origin="friend-code-qr-trigger"
                          onClick={() =>
                            void openModal({
                              kind: "friend-code-qr",
                              target: { accountId },
                              origin: "friend-code-qr-trigger",
                            })
                          }
                        >
                          {messages.people.showFriendInviteQr}
                        </HubButton>
                      </>
                    )}
                  </div>
                  <HubButton
                    type="button"
                    variant="secondary"
                    size="sm"
                    data-focus-origin="profile-trigger"
                    onClick={() =>
                      void openModal({ kind: "profile-edit", target: { accountId }, origin: "profile-trigger" })
                    }
                  >
                    {messages.profile.editProfile}
                  </HubButton>
                </div>
              </div>
            )}
          </HomeHero>
          <HomeAttention accountId={accountId} items={attention} />
        </div>
        <HomeDevices accountId={accountId} devices={devices} />
      </section>
      <ContextSlot title={text.contextTitle}>
        <HomeContext backend={backend} devices={devices} contacts={contacts} />
      </ContextSlot>
    </>
  );
}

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

  useEffect(() => {
    let current = true;
    void getRecentActivity().then(
      (response) => {
        if (current) setActivity({ status: "ready", items: response.items });
      },
      (error: unknown) => {
        if (current) setActivity({ status: "error", code: commandErrorCode(error) });
      },
    );
    return () => {
      current = false;
    };
  }, []);

  function peerName(peerAccountId: string): string {
    const contact = contacts.find((candidate) => candidate.accountId === peerAccountId);
    return contact?.profile?.displayName ?? shortId(peerAccountId);
  }

  return (
    <div data-scope="home-context" data-part="root">
      <ContextCard
        network={{
          network: backend.network.state,
          mailbox: backend.mailbox.state,
          storageDegraded: backend.contentStorageDegraded,
        }}
        voiceLinks={null}
        devices={devices.items.map((device) => ({
          id: `${device.deviceId}:${device.deviceGeneration}`,
          label: device.isLocal ? messages.dock.localDevice : messages.dock.device(device.deviceGeneration, shortId(device.deviceId)),
          state: device.status,
          local: device.isLocal,
        }))}
      />
      <section data-scope="home-context" data-part="activity" aria-labelledby="home-context-activity-title">
        <h3
          id="home-context-activity-title"
          data-scope="home-context"
          data-part="activity-title"
          data-type="panel-title"
        >
          {messages.home.recentActivityTitle}
        </h3>
        {activity.status === "loading" ? (
          <p data-type="caption">{messages.home.recentActivityLoading}</p>
        ) : activity.status === "error" ? (
          <p data-type="caption" role="alert">
            {messages.home.recentActivityFailed(activity.code)}
          </p>
        ) : activity.items.length === 0 ? (
          <HubEmptyState kind="no-activity" size="inline" description={messages.home.recentActivityEmpty} />
        ) : (
          <ul data-scope="home-context" data-part="activity-list">
            {activity.items.slice(0, 6).map((item) => (
              <li key={item.deliveryId} data-scope="home-context" data-part="activity-item">
                <span data-scope="home-context" data-part="activity-direction" aria-hidden="true">
                  {item.direction === "incoming" ? (
                    <ArrowLeftRight aria-hidden="true" size={14} />
                  ) : (
                    <ArrowRight aria-hidden="true" size={14} />
                  )}
                </span>
                <span data-scope="home-context" data-part="activity-peer" lang={userTextLang(peerName(item.peerAccountId))}>
                  {peerName(item.peerAccountId)}
                </span>
                <span data-scope="home-context" data-part="activity-time" data-type="caption">
                  {formatDateTime(item.createdAtMs, localeTag)}
                </span>
                <span data-scope="home-context" data-part="activity-state" data-type="caption" data-state={item.state}>
                  {messages.home.activityState(item.state)}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
