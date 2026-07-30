import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { motion, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { Navigate, Outlet, useLocation } from "react-router";

import type { AccountSnapshot, AppSnapshot } from "../../bridge/backend";
import { HubDock } from "../../features/dock/HubDock";
import { useSpaceListOwner } from "../../features/spaces/useSpaceListOwner";
import { ManagedBackgroundLifecycleOwner } from "../../features/messages/appearance/ManagedBackgroundLifecycleOwner";
import { conversationStore } from "../../features/messages/conversationStore";
import { useI18n } from "../../i18n/I18nProvider";
import type { PersistedEntityRef } from "../../shared/entities/EntityRef";
import {
  hubMotionTransitions,
  hubShellHandoffAnimation,
} from "../../shared/ui/motion/motionConfig";
import Noise from "../../shared/ui/effects/Noise";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { uiLayoutStore } from "../../state/layout/uiLayoutStore";
import { PreferenceEffects } from "../../state/preferences/PreferenceEffects";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { UtilityLayer } from "../../shared/utility/UtilityLayer";
import { useSnapshotCoordinator } from "../bootstrap/SnapshotOwner";
import {
  productLocationState,
  productRoutePaths,
  readProductLocationAccount,
} from "../router/routeDescriptors";
import { GlobalStatusEdge } from "./GlobalStatusEdge";
import { OpenIntentDispatcher } from "../open-intents/OpenIntentOwners";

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

function ReadyDesktopShell({
  backend,
  account,
  revision,
}: ReadyDesktopShellProps) {
  const { messages } = useI18n();
  const coordinator = useSnapshotCoordinator();
  const location = useLocation();
  const inspector = useUtilityStore((state) => state.inspector);
  const toggleInspector = useUtilityStore((state) => state.toggleInspector);
  const openModal = useUtilityStore((state) => state.openModal);
  const command = useUtilityStore((state) => state.command);
  const openCommand = useUtilityStore((state) => state.openCommand);
  const closeCommand = useUtilityStore((state) => state.closeCommand);
  const activityOpen =
    inspector.status === "open" &&
    inspector.descriptor.kind === "network-activity";
  const inspectorOpen = inspector.status === "open";
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState(false);
  const [mobileDockCollapsed, setMobileDockCollapsed] = useState(false);
  const shellRoot = useRef<HTMLElement>(null);
  const reducedMotion = useReducedMotion() ?? false;
  const handoffAnimation = hubShellHandoffAnimation(reducedMotion);
  const locationAccountId = readProductLocationAccount(location.state);
  const spaceList = useSpaceListOwner(account.accountId, revision);

  useEffect(() => {
    conversationStore.getState().activateAccount(account.accountId);
    return () => conversationStore.getState().reset();
  }, [account.accountId]);

  useEffect(() => {
    let cancelled = false;
    const eligibleRefs: PersistedEntityRef[] = account.contacts
      .filter((contact) => contact.state === "accepted")
      .map((contact) => ({
        kind: "contact",
        accountId: contact.accountId,
      }));
    eligibleRefs.push(
      ...account.devices.items.map((device) => ({
        kind: "device" as const,
        deviceId: device.deviceId,
        deviceGeneration: device.deviceGeneration,
      })),
    );
    void (async () => {
      await uiLayoutStore.getState().hydrate(account.accountId);
      if (
        cancelled ||
        uiLayoutStore.getState().accountId !== account.accountId
      ) {
        return;
      }
      void (await uiLayoutStore
        .getState()
        .reconcile(
          eligibleRefs,
          spaceList.authoritativeIds ?? undefined,
        ));
    })();
    return () => {
      cancelled = true;
    };
  }, [
    account.accountId,
    account.contacts,
    account.devices.items,
    spaceList.authoritativeIds,
  ]);

  useEffect(() => {
    if (locationAccountId === account.accountId) {
      shellRoot.current?.focus({ preventScroll: true });
    }
  }, [account.accountId, locationAccountId]);

  if (locationAccountId !== account.accountId) {
    return (
      <Navigate
        to={productRoutePaths.home}
        replace
        state={productLocationState(account.accountId)}
      />
    );
  }

  async function refreshSnapshot() {
    if (refreshing) return;
    setRefreshing(true);
    setRefreshError(false);
    try {
      await coordinator.refresh();
    } catch {
      setRefreshError(true);
    } finally {
      setRefreshing(false);
    }
  }

  return (
    <motion.main
      ref={shellRoot}
      className="shell product-root"
      tabIndex={-1}
      data-onboarding-shell-handoff=""
      data-handoff-motion={reducedMotion ? "static" : "bounded"}
      data-handoff-media="static"
      initial={false}
      animate={handoffAnimation.animate}
      transition={
        reducedMotion
          ? { duration: 0 }
          : hubMotionTransitions.utility
      }
    >
      <Noise />
      <PreferenceEffects accountId={account.accountId} />
      <ManagedBackgroundLifecycleOwner />
      <OpenIntentDispatcher
        accountId={account.accountId}
        revision={revision}
      />
      <div
        className={`product-shell${inspectorOpen ? " utility-inspector-open" : ""}${
          mobileDockCollapsed ? " mobile-dock-collapsed" : ""
        }`}
      >
        <GlobalStatusEdge
          activityOpen={activityOpen}
          refreshing={refreshing}
          commandOpen={command.status === "open"}
          onToggleCommand={() => {
            if (command.status === "open") {
              closeCommand(command.sessionId);
              return;
            }
            void openCommand({
              kind: "command",
              target: { scope: "global" },
              origin: "command-shortcut",
            });
          }}
          onToggleActivity={() =>
            void toggleInspector({
              kind: "network-activity",
              target: { scope: "recent" },
              origin: "activity-trigger",
            })
          }
          onRefresh={() => void refreshSnapshot()}
          onEditProfile={() =>
            void openModal({
              kind: "profile-edit",
              target: { accountId: account.accountId },
              origin: "profile-trigger",
            })
          }
        />

        <div className="product-workspace">
          <HubDock
            accountId={account.accountId}
            contacts={account.contacts}
            devices={account.devices}
            spaces={spaceList.spaces}
            activityOpen={activityOpen}
            collapsed={mobileDockCollapsed}
            onToggleCollapsed={() =>
              setMobileDockCollapsed((collapsed) => !collapsed)
            }
            onToggleActivity={() =>
              void toggleInspector({
                kind: "network-activity",
                target: { scope: "recent" },
                origin: "activity-trigger",
              })
            }
          />

          <section className="product-view">
            {(refreshError ||
              backend.prereleaseDataArchived ||
              backend.contentStorageDegraded) && (
              <div className="product-notices" role="status">
                {refreshError && (
                  <span className="product-refresh-error" role="alert">
                    <AlertIcon aria-hidden="true" size={15} />
                    {messages.app.refreshFailed}
                  </span>
                )}
                {backend.prereleaseDataArchived && (
                  <span>
                    <AlertIcon aria-hidden="true" size={15} />
                    {messages.app.prereleaseDataArchived}
                  </span>
                )}
                {backend.contentStorageDegraded && (
                  <span>
                    <AlertIcon aria-hidden="true" size={15} />
                    {messages.app.contentStorageDegraded}
                  </span>
                )}
              </div>
            )}
            <Outlet />
          </section>
        </div>

        <UtilityLayer />
      </div>
    </motion.main>
  );
}
