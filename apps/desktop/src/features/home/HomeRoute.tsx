import { PenLine, UserPlus } from "lucide-react";
import { memo, useState } from "react";

import { ContextSlot } from "../../app/shell/RegionSlots";
import { useHomePlace, type PlaceRef } from "../../state/appearance/spaceArtStore";
import { isCatalogImageId } from "../../shared/ui/art/catalogModel";
import type {
  AppSnapshot,
  ContactSnapshot,
  DeviceListSnapshot,
  ProfileSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { useUtilityStore } from "../../state/utility/utilityStore";
import type { RefreshState } from "../../state/canonical/canonicalStore";
import { FriendCodeCard } from "../people/FriendCodeCard";
import { HomeAttention } from "./HomeAttention";
import { HomeDevices } from "./HomeDevices";
import { HomeNav } from "./HomeNav";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import "../../mobile/MobileLanding.css";
import { MobileHome } from "../../mobile/MobileHome";
import { HomePanel } from "./HomePanel";
import { HomeRecent } from "./HomeRecent";
import { HomeContext } from "./HomeContext";
import { HomeFirstSpaceWelcome } from "../onboarding/firstSpace/HomeFirstSpaceWelcome";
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

  if (mobile) {
    return (
      <>
        <HomeFirstSpaceWelcome accountId={accountId} />
        <MobileHome key={accountId} accountId={accountId} profile={profile} contacts={contacts} backend={backend} refreshState={refreshState} />
      </>
    );
  }

  return (
    <>
      <HomeFirstSpaceWelcome accountId={accountId} />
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
        {/* Needs attention leads the row (decision 2026-09-29: the call, requests and unread Spaces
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
