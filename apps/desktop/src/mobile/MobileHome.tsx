import { ChevronRight, PenLine, Plus, Settings } from "lucide-react";
import { useEffect, useState } from "react";
import { Link, useNavigate } from "react-router";
import type { AppSnapshot, ContactSnapshot, ProfileSnapshot } from "../bridge/backend";
import type { RefreshState } from "../state/canonical/canonicalStore";
import { useUtilityStore } from "../state/utility/utilityStore";
import { useSnapshotCoordinator } from "../app/bootstrap/SnapshotOwner";
import { buildConversationRoute, buildSettingsRoute, buildSpaceChannelRoute, productLocationState, productRoutePaths } from "../app/router/routeDescriptors";
import { ACCOUNT_ROW_AVATAR_SIZE, AccountAvatar } from "../shared/ui/account/AccountAvatar";
import { addAccount, switchToAccount } from "../features/accounts/accountActions";
import { accountMenuItems } from "../features/accounts/accountMenu";
import { loadAccounts, useAccounts } from "../features/accounts/accountsStore";
import { countIncomingFriendRequests } from "../features/people/peopleModel";
import { knownContactProfile } from "../features/people/knownContactProfiles";
import { useDmSummaries } from "../features/messages/useDmSummaries";
import { withoutPreviewSecrets } from "../features/messageBody/previewText";
import { useI18n } from "../i18n/I18nProvider";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import type { HubMenuEntry } from "../shared/ui/primitive/HubMenu";
import { useConfirm } from "../shared/ui/overlay/useConfirm";
import { homePlace } from "../app/shell/spaceTravel";
import { useMobileSlot } from "../shared/theme/mobileKit";
import { MobileFriendCode } from "./MobileFriendCode";
import { MobileMenu } from "./MobileMenu";
import { useMobileHomeSpaces } from "./useMobileHomeSpaces";
import { useMobileHomeCopy } from "./mobileHomeCopy";
import "./MobileHome.css";
import { clockTimeFormat } from "../i18n/format";

export function MobileHome({ accountId, profile, contacts, backend, refreshState }: {
  accountId: string; profile: ProfileSnapshot | null; contacts: readonly ContactSnapshot[];
  backend: AppSnapshot["backend"]; refreshState: RefreshState;
}) {
  const { locale, messages, localeTag } = useI18n();
  const copy = useMobileHomeCopy();
  const openModal = useUtilityStore(state => state.openModal);
  const snapshot = useSnapshotCoordinator();
  const navigate = useNavigate();
  const confirm = useConfirm();
  const accounts = useAccounts();
  const accountText = messages.accounts;
  useEffect(() => {
    void loadAccounts();
  }, []);
  const [retrying, setRetrying] = useState(false);
  const [hour] = useState(() => new Date().getHours());
  const period = hour < 5 ? "night" : hour < 12 ? "morning" : hour < 18 ? "afternoon" : hour < 22 ? "evening" : "night";
  const pending = countIncomingFriendRequests(contacts);
  const unread = useMobileHomeSpaces(accountId);
  const state = productLocationState(accountId);
  const HomeHero = useMobileSlot("MobileHomeHero");
  const accountItems: HubMenuEntry[] = [
    ...((accounts.entries ?? []).length > 1 ? accountMenuItems({
      entries: accounts.entries ?? [],
      text: accountText,
      icon: (row, label, showState) => (
        <AccountAvatar entry={row} name={label} showState={showState} size={ACCOUNT_ROW_AVATAR_SIZE} />
      ),
      onSelect: (row) => void switchToAccount(row, confirm, accountText, locale),
    }) : []),
    {
      id: "add-account",
      label: accountText.menu.add,
      icon: <Plus size={20} aria-hidden="true" />,
      onSelect: () => addAccount(locale),
    },
    {
      id: "manage-accounts",
      label: accountText.menu.manage,
      icon: <Settings size={20} aria-hidden="true" />,
      onSelect: () => navigate(buildSettingsRoute("accounts"), {
        state: productLocationState(accountId),
      }),
    },
  ];
  const greeting = <header className="mobile-home-profile">
      <MobileMenu
        label={accountText.menu.switch}
        items={accountItems}
        trigger={{
          kind: "custom",
          render: (props) => (
            <button {...props} type="button" data-mobile-account-trigger=""
              aria-label={accountText.menu.switch}
              className="mobile-home-avatar"
            >
              <HubAvatar seed={accountId} name={profile?.displayName ?? messages.home.setUpProfileTitle} size="lg" standalone={false} />
            </button>
          ),
        }}
      />
      <div><p className="mobile-home-caption">{messages.home.greetingLead(period)}</p>
        <h1 dir="auto">{profile?.displayName ?? messages.home.setUpProfileTitle}</h1>
        {profile?.status && <p className="mobile-home-status" dir="auto">{profile.status}</p>}
      </div>
      <HubIconButton label={messages.profile.editProfile} icon={<PenLine size={20} />} data-focus-origin="profile-trigger"
        onClick={() => void openModal({ kind: "profile-edit", target: { accountId }, origin: "profile-trigger" })} />
    </header>;
  return <div className="mobile-home" data-kit-hero={HomeHero ? "" : undefined}>
    {HomeHero ? <HomeHero place={homePlace()}>{greeting}</HomeHero> : greeting}
    {pending > 0 && <Link className="mobile-home-request" to={productRoutePaths.people} state={state}>
      <span><strong>{copy.requests(pending)}</strong><small>{copy.review}</small></span><ChevronRight aria-hidden="true" size={20} />
    </Link>}
    {(backend.contentStorageDegraded || backend.network.state === "error" || refreshState.kind === "error") && <section className="mobile-home-notices" aria-label={messages.home.attention}>
      {backend.contentStorageDegraded && <Link to={buildSettingsRoute("contribution")} state={state}>{copy.storage}</Link>}
      {backend.network.state === "error" && <Link to={productRoutePaths.activity} state={state}>{copy.network}</Link>}
      {refreshState.kind === "error" && <div><p role="alert">{messages.home.refreshFailed(refreshState.code)}</p><p className="mobile-home-caption">{messages.home.refreshFailedDetail}</p>
        <HubButton type="button" variant="secondary" state={Boolean(retrying) ? "busy" : "idle"} onClick={() => { if (retrying) return; setRetrying(true); void snapshot.refresh().catch(() => undefined).finally(() => setRetrying(false)); }}>{copy.retry}</HubButton></div>}
    </section>}
    {/* Read aloud only: a line that comes and goes moves everything below it. The logo shows it. */}
    <p className="hub-visually-hidden" role="status">{refreshState.kind === "refreshing" ? copy.checking : ""}</p>
    <MobileHomeRecentMessages accountId={accountId} contacts={contacts} />
    {unread.rows.length > 0 && <section className="mobile-home-section"><h2>{messages.home.unreadSpacesTitle}</h2>
      {unread.rows.slice(0, 5).map(space => <Link key={space.spaceId} className="mobile-home-row" to={buildSpaceChannelRoute(space.spaceId, space.channels[0].channelId)} state={state}>
        <span><strong>{space.name}</strong><small>{space.channels.slice(0, 2).map(channel => `#${channel.name}`).join(" · ")}</small></span>
        <span className="mobile-home-count">{new Intl.NumberFormat(localeTag).format(space.total)}{space.saturated ? "+" : ""}</span>
      </Link>)}
    </section>}
    {unread.mentions.length > 0 && <section className="mobile-home-section"><h2>{copy.mentions}</h2>
      {unread.mentions.slice(0, 5).map(space => <Link key={space.spaceId} className="mobile-home-row" to={buildSpaceChannelRoute(space.spaceId, space.channelId)} state={state}>
        <span><strong>{space.name}</strong></span><span className="mobile-home-count">{new Intl.NumberFormat(localeTag).format(space.count)}{space.partial ? "+" : ""}</span>
      </Link>)}
    </section>}
    <p className="hub-visually-hidden" role="status">{unread.loading && unread.rows.length === 0 ? copy.spacesLoading : ""}</p>
    {unread.failed && <Link className="mobile-home-caption" to={productRoutePaths.spaces} state={state}>{copy.spacesFailed}</Link>}
    <MobileFriendCode key={accountId} accountId={accountId} />
  </div>;
}

function MobileHomeRecentMessages({ accountId, contacts }: { accountId: string; contacts: readonly ContactSnapshot[] }) {
  const copy = useMobileHomeCopy();
  const { localeTag, messages } = useI18n();
  const previewLabels = messages.notifications.toast;
  const { summaries, ensure } = useDmSummaries(accountId, contacts);
  const accepted = contacts.filter(contact => contact.state === "accepted");
  const rows = accepted.flatMap(contact => {
    const summary = summaries[contact.accountId];
    return summary?.hasHistory ? [{ contact, summary }] : [];
  }).sort((left, right) => (right.summary.updatedAt ?? 0) - (left.summary.updatedAt ?? 0)).slice(0, 5);
  const failed = accepted.filter(contact => summaries[contact.accountId]?.status === "error");
  const loading = accepted.slice(0, 12).some(contact => { const summary = summaries[contact.accountId]; return !summary || summary.status === "idle" || summary.status === "loading"; });
  const skeletons = loading ? Math.max(0, Math.min(5, accepted.length) - rows.length) : 0;
  return <section className="mobile-home-section"><div className="mobile-home-section-heading"><h2>{copy.recent}</h2><Link to={productRoutePaths.messages} state={productLocationState(accountId)}>{copy.allMessages}</Link></div>
    {rows.map(({ contact, summary }) => {
      const name = contact.profile?.displayName ?? knownContactProfile(contact.accountId)?.displayName ?? copy.friend;
      return <Link key={contact.accountId} className="mobile-home-dm" to={buildConversationRoute(contact.accountId)} state={productLocationState(accountId)}>
      <HubAvatar seed={contact.accountId} name={name} size="md" standalone={false} />
      <span className="mobile-home-dm-copy"><strong dir="auto">{name}</strong><small dir="auto">{summary.preview == null ? "" : withoutPreviewSecrets(summary.preview, previewLabels, true)}</small></span>
      <span className="mobile-home-dm-meta">{summary.updatedAt !== null && <time dateTime={new Date(summary.updatedAt).toISOString()}>{clockTimeFormat(localeTag).format(summary.updatedAt)}</time>}
        {summary.unread > 0 && <span className="mobile-home-count">{summary.unread}{summary.unreadPartial ? "+" : ""}</span>}
      </span>
    </Link>; })}
    {Array.from({ length: skeletons }, (_, index) => <div key={`loading-${index}`} className="mobile-home-dm mobile-home-dm-skeleton" aria-hidden="true">
      <span className="mobile-home-skeleton-avatar" />
      <span className="mobile-home-dm-copy"><span className="mobile-home-skeleton-name" /><span className="mobile-home-skeleton-preview" /></span>
      <span className="mobile-home-dm-meta"><span className="mobile-home-skeleton-time" /></span>
    </div>)}
    {loading && <p className="hub-visually-hidden" role="status">{copy.loading}</p>}
    {!loading && rows.length === 0 && <p className="mobile-home-caption">{failed.length > 0 ? copy.failed : copy.empty}</p>}
    {failed.length > 0 && <HubButton type="button" variant="secondary" onClick={() => failed.forEach(contact => ensure(contact.accountId))}>{copy.retry}</HubButton>}
  </section>;
}
