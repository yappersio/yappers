import { inboxLifetimeKey } from "../notifications/inboxLifetime";
import { GroupCallNotice } from "../../features/groups/GroupCallNotice";
import { useGroupsOwner } from "../../features/groups/groupData";
// The product shell's root route (design-system 9): the account-bound
// guard, the account's owners (conversations, the Dock document, Space voice
// and screen sharing, the Space lists' refetches on every route, the notice of a
// Space its owner deleted, notifications, open intents, managed backgrounds), the portal
// engine's host, the shell frame with its
// regions, and the Utility Layer.

import { useEffect } from "react";
import { Navigate, useLocation } from "react-router";

import type { AccountSnapshot, AppSnapshot } from "../../bridge/backend";
import {
  ManagedBackgroundLifecycleOwner,
} from "../../features/messages/appearance/ManagedBackgroundLifecycleOwner";
import { DmCallIncomingHost } from "../../features/messages/calls/DmCallIncomingCard";
import { DmCallPermissionHost } from "../../features/messages/calls/DmCallPermissionHost";
import { useDmCallOwner } from "../../features/messages/calls/useDmCallOwner";
import { CurrentDeviceRevocationOwner } from "../../features/devices/CurrentDeviceRevocation";
import { conversationStore } from "../../features/messages/conversationStore";
import { useGifKeyPresence } from "../../features/expressions/gifKeyPresenceStore";
import { NativeSourcePickerHost } from "../../features/screenShare/NativeSourcePicker";
import { ScreenShareNoticeHost } from "../../features/screenShare/ScreenShareNoticeHost";
import { ControlOverlayHost } from "../../features/screenShare/ControlOverlayHost";
import { ControlRequestToasts } from "../../features/screenShare/ControlRequestToasts";
import { DrawRequestToasts } from "../../features/screenShare/DrawRequestToasts";
import { useScreenShareOwner } from "../../features/screenShare/screenShareOwner";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { useScopedDeletedSpaces } from "../../features/scopedSpaces/useScopedDeletedSpaces";
import { useScopedSpaceListOwner } from "../../features/scopedSpaces/useScopedSpaceListOwner";
import { FirstRunHintHost } from "../../features/onboarding/firstSpace/FirstRunHintHost";
import { StickerCatalogAutoUpdate } from "../../features/expressions/StickerCatalogAutoUpdate";
import { clearForumThumbCache } from "../../features/scopedSpaces/threads/ScopedForumThumb";
import {
  useScopedSpacesInvalidationOwner,
} from "../../features/scopedSpaces/useScopedSpacesInvalidationOwner";
import { useScopedVoiceOwner } from "../../features/scopedSpaces/useScopedVoiceOwner";
import { useVoiceJoinNotice } from "../../features/scopedSpaces/useVoiceJoinNotice";
import { PortalHost } from "../../shared/ui/portal/PortalHost";
import { UtilityLayer } from "../../shared/utility/UtilityLayer";
import { PersonProfileProvider } from "../../features/profile/PersonProfileHost";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { uiLayoutStore } from "../../state/layout/uiLayoutStore";
import { NotificationOwner } from "../notifications/NotificationOwner";
import { PokeOwner } from "../../features/messages/PokeOwner";
import { reportDmPhotoDownloads } from "../../features/downloads/dmPhotoDownloads";
import { OpenIntentDispatcher } from "../open-intents/OpenIntentOwners";
import {
  productLocationState,
  productRoutePaths,
  readProductLocationAccount,
} from "../router/routeDescriptors";
import { ShellFrame } from "./ShellFrame";
import { MobileShell } from "../../mobile/MobileShell";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useDmSummaryOwner } from "../../features/messages/useDmSummaries";
import type { SwitcherStatus } from "./useSwitcherItem";
import { useDurableSendsOwner } from "../../features/composer/durableSends";
import { ScopedJoinRequestsSheetHost } from "../../features/scopedSpaces/ScopedJoinRequestsSheet";
import { useScopedJoinsOwner } from "../../features/scopedSpaces/useScopedJoinsOwner";
import { MessageClockNotice } from "../../features/messageClock/MessageClockNotice";
import {
  MirrorDiskNotice,
  MirrorLimitNotice,
} from "../../features/scopedSpaces/ScopedMirrorControl";
import { RestoreOwner } from "../../features/restore/RestoreOwner";
import { WebxdcHost } from "../../features/webxdc/WebxdcHost";
import { ActivityStatusOwner } from "../../features/activityStatus/ActivityStatusOwner";

type ReadyAccount = Extract<AccountSnapshot, { state: "ready" }>;

interface ReadyDesktopShellProps {
  backend: AppSnapshot["backend"];
  account: ReadyAccount;
  revision: number;
}

export function DesktopShell() {
  const loadState = useCanonicalStore((state) => state.loadState);
  if (
    loadState.kind !== "ready" ||
    loadState.snapshot.account.state !== "ready" ||
    loadState.snapshot.account.backupPending
  ) {
    return null;
  }
  return (
    <ReadyDesktopShell
      backend={loadState.snapshot.backend}
      account={loadState.snapshot.account}
      revision={loadState.snapshot.revision}
    />
  );
}

function ReadyDesktopShell({ backend, account, revision }: ReadyDesktopShellProps) {
  useDmSummaryOwner(account.accountId);
  useGroupsOwner(account.accountId);
  // FE-02: the messages sent but not committed before a quit or a crash go back into the queues.
  useDurableSendsOwner(account.accountId);
  const Frame = isMobileRuntime() ? MobileShell : ShellFrame;
  const location = useLocation();
  const locationAccountId = readProductLocationAccount(location.state);
  const spaceList = useScopedSpaceListOwner(account.accountId);
  const listEntry = useScopedSpaceQuery(account.accountId, SCOPED_SPACE_LIST_KEY);
  const listStatus: SwitcherStatus =
    spaceList.spaces.length > 0 ||
    listEntry?.status === "ready" ||
    listEntry?.status === "refreshing"
      ? "ready"
      : listEntry?.status === "error"
        ? "error"
        : "loading";
  // Space voice and its push-to-talk key outlive the Spaces route (plan
  // slice V9): a voice session keeps running on every route.
  useScopedVoiceOwner(account.accountId);
  useVoiceJoinNotice(account.accountId);
  // A DM call rings and is answered on every route too (test round 1, wave 3).
  useDmCallOwner(account.accountId);
  // So does screen sharing (T13): a share and a watch go on when the stage is not open.
  useScreenShareOwner(account.accountId);
  // So does every cached Space list's refetch on its invalidation (plan slice
  // T5): the switcher's unread counts, the badge on the app icon and the
  // notifications read them on every route, not only while a Space is open.
  useScopedSpacesInvalidationOwner(account.accountId);
  // A Space its owner deleted is told to the member and left for them, whichever
  // route is open (test round 1, T29a).
  useScopedDeletedSpaces(account.accountId);
  // Join requests on both sides: this device waits for some and approves others.
  useScopedJoinsOwner(account.accountId);

  // Which waiting photos of direct messages the app may fetch by itself.
  useEffect(() => reportDmPhotoDownloads(), [account.accountId]);

  useEffect(() => {
    clearForumThumbCache();
    conversationStore.getState().activateAccount(account.accountId);
    useGifKeyPresence.getState().reset();
    return () => {
      conversationStore.getState().reset();
      useGifKeyPresence.getState().reset();
    };
  }, [account.accountId]);

  useEffect(() => {
    let cancelled = false;
    // The Dock holds Spaces only (D12 as amended).
    void (async () => {
      await uiLayoutStore.getState().hydrate(account.accountId);
      if (cancelled || uiLayoutStore.getState().accountId !== account.accountId) {
        return;
      }
      void (await uiLayoutStore
        .getState()
        .reconcile(spaceList.authoritativeIds ?? undefined));
    })();
    return () => {
      cancelled = true;
    };
  }, [account.accountId, spaceList.authoritativeIds]);

  if (locationAccountId !== account.accountId) {
    return (
      <Navigate
        to={productRoutePaths.home}
        replace
        state={productLocationState(account.accountId)}
      />
    );
  }

  return (
    <>
      <ManagedBackgroundLifecycleOwner />
      <StickerCatalogAutoUpdate accountId={account.accountId} />
      <CurrentDeviceRevocationOwner />
      <NotificationOwner key={inboxLifetimeKey(account)} accountId={account.accountId} />
      <PokeOwner accountId={account.accountId} />
      <GroupCallNotice accountId={account.accountId} />
      <OpenIntentDispatcher accountId={account.accountId} revision={revision} />
      <DmCallIncomingHost accountId={account.accountId} />
      <DmCallPermissionHost />
      <ScreenShareNoticeHost />
      <DrawRequestToasts />
      <ControlRequestToasts />
      <ControlOverlayHost />
      <NativeSourcePickerHost />
      <ScopedJoinRequestsSheetHost accountId={account.accountId} />
      <MessageClockNotice accountId={account.accountId} />
      <MirrorDiskNotice />
      <MirrorLimitNotice />
      <RestoreOwner accountId={account.accountId} />
      <PortalHost />
      <PersonProfileProvider accountId={account.accountId}>
        <Frame
          accountId={account.accountId}
          profile={account.profile}
          backend={backend}
          spaces={spaceList.spaces}
          listStatus={listStatus}
        />
        <FirstRunHintHost accountId={account.accountId} />
      </PersonProfileProvider>
      <WebxdcHost accountId={account.accountId} profileName={account.profile?.displayName ?? null} />
      {/* Activity detection is desktop-only and off by default; phones display what others share. */}
      <ActivityStatusOwner accountId={account.accountId} />
      <UtilityLayer />
    </>
  );
}
