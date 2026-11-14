// The recovery flow's owner: it reads the journal when it opens, scans on request, starts the
// selected import, follows it by polling the journal, and offers the job on the first start after
// "Recover data" moved the data aside. The old folder is never written here; every action is one of
// the host's own `salvage_*` commands.

import { createStore } from "zustand/vanilla";
import { useStore } from "zustand";
import { useEffect, useRef, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import {
  salvageImport,
  salvageScan,
  salvageSkip,
  salvageStatus,
  type SalvageStatus,
} from "../../bridge/salvageBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { productRouter } from "../../app/router/router";
import { productLocationState } from "../../app/router/routeDescriptors";
import type { AccountSnapshot, AppSnapshot } from "../../bridge/backend";
import { SalvageFlowView } from "./SalvageFlowView";
import { defaultSelection, importSelection } from "./salvageModel";
import {
  clearRecoveryOfferPending,
  peekRecoveryOfferPending,
} from "../../app/recoveryOfferSignal";

const flow = createStore<{ open: boolean }>(() => ({ open: false }));

/** Opens the recovery screen from Settings > Storage, or after a "Recover data" restart. */
export function openSalvageFlow(): void {
  flow.setState({ open: true });
}

/** Closes it; the host job, its journal and the old folder stay as they are. */
export function closeSalvageFlow(): void {
  flow.setState({ open: false });
}

/** What a pending offer does at a start: keep waiting, offer again, or forget the mark. */
export function recoveryOfferAction(
  accountState: AccountSnapshot["state"] | null,
  status: SalvageStatus | null,
): "wait" | "offer" | "clear" {
  if (accountState === null) return "wait";
  if (accountState !== "uninitialized") return "clear";
  if (status === null) return "wait";
  if (
    status.source === null ||
    status.state === "unavailable" ||
    status.state === "completed" ||
    status.state === "skipped"
  ) {
    return "clear";
  }
  return "offer";
}

/**
 * Mounts the one recovery screen and offers it after a "Recover data" restart. The offer keeps its
 * flag while the account is uninitialized, so "Not now" offers again on the next start instead of
 * leaving an empty app with no way to the old data. A deliberate "Start fresh" leaves no flag, and
 * an account, a completed job or a skipped one clears it; Settings > Storage lists the folder
 * either way.
 */
export function SalvageOwner() {
  const account = useCanonicalStore((state) =>
    state.loadState.kind === "ready" ? state.loadState.snapshot.account : null,
  );
  const accountState = account?.state ?? null;
  const accountReady = account?.state === "ready";
  const accountId = account?.state === "ready" ? account.accountId : null;
  useEffect(() => {
    if (!peekRecoveryOfferPending()) return;
    if (recoveryOfferAction(accountState, null) === "clear") {
      clearRecoveryOfferPending();
      return;
    }
    if (accountState === null) return;
    let alive = true;
    void salvageStatus()
      .then((status) => {
        if (!alive) return;
        const action = recoveryOfferAction(accountState, status);
        if (action === "clear") clearRecoveryOfferPending();
        if (action === "offer") openSalvageFlow();
      })
      .catch(() => {
        // The offer waits for the next start; Settings still lists the folder.
      });
    return () => {
      alive = false;
    };
  }, [accountState]);
  return <SalvageFlowHost accountReady={accountReady} accountId={accountId} />;
}

function SalvageFlowHost({
  accountReady,
  accountId,
}: {
  accountReady: boolean;
  accountId: string | null;
}) {
  const open = useStore(flow, (state) => state.open);
  return open ? (
    <SalvageFlowController
      accountReady={accountReady}
      accountId={accountId}
      onClose={closeSalvageFlow}
    />
  ) : null;
}

function SalvageFlowController({
  accountReady,
  accountId,
  onClose,
}: {
  accountReady: boolean;
  accountId: string | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.salvage;
  const confirm = useConfirm();
  const [status, setStatus] = useState<SalvageStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [scanning, setScanning] = useState(false);
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  const [password, setPassword] = useState("");
  const [passwordNeeded, setPasswordNeeded] = useState(false);
  const initialized = useRef("");
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    void salvageStatus()
      .then((next) => {
        if (!alive.current) return;
        setStatus(next);
        setPasswordNeeded(next.rootNeedsPassword);
        setLoading(false);
      })
      .catch((error) => {
        if (!alive.current) return;
        setErrorCode(commandErrorCode(error));
        setLoading(false);
      });
    return () => {
      alive.current = false;
    };
  }, []);

  // A fresh scan or a failed run starts from every category the current keys can bring back.
  useEffect(() => {
    if (status === null) return;
    if (
      status.state !== "scanned" &&
      status.state !== "failed" &&
      status.state !== "skipped" &&
      status.state !== "cancelled"
    ) {
      return;
    }
    const key = `${status.state}:${status.updatedAtMs}`;
    if (initialized.current === key) return;
    initialized.current = key;
    setSelected(new Set(defaultSelection(status, accountReady)));
  }, [status, accountReady]);

  // An old vault that asks for a password, whether the scan already says so or the import finds
  // out, shows the one password field. An unreadable root or device key only stays its error line.
  useEffect(() => {
    if (status?.error === "salvage_password_required") setPasswordNeeded(true);
  }, [status?.error]);

  // Live progress: the journal is the only state, and the import task writes it as it goes.
  useEffect(() => {
    if (status?.state !== "importing") return;
    let cancelled = false;
    let timer = 0;
    const tick = async () => {
      try {
        const next = await salvageStatus();
        if (cancelled) return;
        setStatus(next);
        if (next.state === "importing") {
          timer = window.setTimeout(() => void tick(), 800);
        }
      } catch {
        if (!cancelled) timer = window.setTimeout(() => void tick(), 1_500);
      }
    };
    timer = window.setTimeout(() => void tick(), 700);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [status?.state]);

  async function scan() {
    if (scanning || busy) return;
    setScanning(true);
    setErrorCode(null);
    try {
      const next = await salvageScan();
      if (!alive.current) return;
      setStatus(next);
      setPasswordNeeded(next.rootNeedsPassword);
    } catch (error) {
      if (alive.current) setErrorCode(commandErrorCode(error));
    } finally {
      if (alive.current) setScanning(false);
    }
  }

  async function startImport() {
    if (status === null || busy || scanning) return;
    const categories = importSelection(status, selected, accountReady);
    if (categories.length === 0) {
      setErrorCode("salvage_category_invalid");
      return;
    }
    setBusy(true);
    setErrorCode(null);
    try {
      const next = await salvageImport(categories, password === "" ? undefined : password);
      if (!alive.current) return;
      setStatus(next);
      if (next.rootNeedsPassword) setPasswordNeeded(true);
    } catch (error) {
      if (!alive.current) return;
      const code = commandErrorCode(error);
      setErrorCode(code);
      if (code === "salvage_password_required") setPasswordNeeded(true);
    } finally {
      if (alive.current) setBusy(false);
    }
  }

  function openSettings() {
    onClose();
    if (accountId === null) return;
    void productRouter.navigate("/settings/contribution", {
      state: productLocationState(accountId),
    });
  }

  function skip() {
    if (busy || scanning) return;
    void (async () => {
      const answer = await confirm({
        title: text.skipTitle,
        description: text.skipDetail,
        confirmLabel: text.skipConfirm,
        cancelLabel: text.keepRecovering,
        tone: "danger",
      });
      if (answer.status !== "confirmed") return;
      setBusy(true);
      setErrorCode(null);
      try {
        const next = await salvageSkip();
        if (alive.current) setStatus(next);
      } catch (error) {
        if (alive.current) setErrorCode(commandErrorCode(error));
      } finally {
        if (alive.current) setBusy(false);
      }
    })();
  }

  return (
    <SalvageFlowView
      status={status}
      loading={loading}
      scanning={scanning}
      busy={busy}
      errorCode={errorCode}
      selected={selected}
      password={password}
      passwordNeeded={passwordNeeded}
      accountReady={accountReady}
      onClose={onClose}
      onScan={() => void scan()}
      onToggle={(key, checked) =>
        setSelected((current) => {
          const next = new Set(current);
          if (checked) next.add(key);
          else next.delete(key);
          return next;
        })
      }
      onPasswordChange={setPassword}
      onImport={() => void startImport()}
      onSkip={skip}
      onOpenSettings={openSettings}
    />
  );
}
