// The page's account boot (#156): the pending page-storage purges run first, then
// `accounts_bind_ui`, the slot mirror is corrected (with one reload) before any account UI
// reads it, and data left by slots the device no longer lists is swept. Until this has
// answered, `get_app_snapshot` and the lock status wait, so the page never reads another
// account's shell.

import {
  accountsBindUi,
  accountsList,
  listenForAccountsPhase,
  webStoragePurgeAck,
  webStoragePurgePending,
  type AccountBinding,
  type AccountSlotEntry,
} from "../../bridge/accountsBridge";
import {
  ACTIVE_SLOT_KEY,
  correctSlotMirror,
  deviceSessionStorage,
  deviceStorage,
  MIRROR_RELOAD_KEY,
  purgeSlotStorage,
  slotMirrorValue,
  sweepForeignSlots,
} from "../../shared/storage/scopedStorage";
import { beginHostSwitching } from "../../features/accounts/switchingStore";

export interface AccountBootResult {
  /** `null` when the bind itself failed; the snapshot then reports the failure. */
  binding: AccountBinding | null;
  /** The mirror was corrected and the page is reloading. */
  reloaded: boolean;
}

export interface AccountBootDependencies {
  purgePending(): Promise<string[]>;
  purgeStorage(slots: readonly string[]): Promise<void>;
  acknowledgePurge(slots: readonly string[]): Promise<void>;
  bind(): Promise<AccountBinding>;
  list(): Promise<AccountSlotEntry[]>;
  /** Whether the slot mirror names the binding's slot at its storage epoch. */
  mirrorMatches(binding: AccountBinding): boolean;
  writeMirror(binding: AccountBinding): void;
  sweep(slots: readonly string[]): Promise<void>;
  reload(): void;
  reloadGuardUsed(): boolean;
  useReloadGuard(): void;
  clearReloadGuard(): void;
}

function guardUsed(): boolean {
  try {
    return deviceSessionStorage.getItem(MIRROR_RELOAD_KEY) === "1";
  } catch {
    return false;
  }
}

function useGuard(): void {
  try {
    deviceSessionStorage.setItem(MIRROR_RELOAD_KEY, "1");
  } catch {
    // Without a guard a broken mirror would reload forever; the host's own write is the cure.
  }
}

function clearGuard(): void {
  try {
    deviceSessionStorage.removeItem(MIRROR_RELOAD_KEY);
  } catch {
    // The next boot clears it.
  }
}

const realDependencies: AccountBootDependencies = {
  purgePending: webStoragePurgePending,
  purgeStorage: purgeSlotStorage,
  acknowledgePurge: webStoragePurgeAck,
  bind: accountsBindUi,
  list: accountsList,
  mirrorMatches: (binding) => {
    try {
      return deviceStorage.getItem(ACTIVE_SLOT_KEY) === slotMirrorValue(binding.slot, binding.storageEpoch);
    } catch {
      return false;
    }
  },
  writeMirror: (binding) => {
    correctSlotMirror(binding.slot, binding.storageEpoch);
  },
  sweep: sweepForeignSlots,
  reload: () => window.location.reload(),
  reloadGuardUsed: guardUsed,
  useReloadGuard: useGuard,
  clearReloadGuard: clearGuard,
};

/** How long one boot waits for the pending page-storage purge before it binds anyway. */
export const PURGE_WAIT_MS = 15_000;

/** Settles `true` when `work` finished within `ms`, `false` when it failed or took longer. */
function finishedWithin(work: Promise<void>, ms: number): Promise<boolean> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), ms);
    work.then(
      () => {
        clearTimeout(timer);
        resolve(true);
      },
      () => {
        clearTimeout(timer);
        resolve(false);
      },
    );
  });
}

/**
 * Purges the slots a wipe left behind (the host refuses to bind until they are
 * acknowledged), then binds, corrects the slot mirror once (one reload) and
 * sweeps the slots `accounts_list` no longer names. A root-scope failure
 * answers no slot and is left for the startup screen. A purge that fails or
 * hangs is not acknowledged and the boot still binds: the host refuses only a
 * bounded number of binds for it, so a WebView that can never delete the data
 * does not keep the account closed for good (never-brick D03).
 */
export async function runAccountBoot(
  deps: AccountBootDependencies,
  purgeWaitMs: number = PURGE_WAIT_MS,
): Promise<AccountBootResult> {
  const pending = await deps.purgePending();
  if (pending.length > 0 && (await finishedWithin(deps.purgeStorage(pending), purgeWaitMs))) {
    await deps.acknowledgePurge(pending);
  }
  const binding = await deps.bind();
  if (binding.slot === "") {
    // The picker or a root failure: there is no account scope to mirror, but the list still
    // tells which slots are gone and their leftover storage is swept.
    deps.clearReloadGuard();
    const entries = await deps.list().catch(() => null);
    if (entries !== null) await deps.sweep(entries.map((entry) => entry.slot));
    return { binding, reloaded: false };
  }
  if (!deps.mirrorMatches(binding)) {
    deps.writeMirror(binding);
    if (!deps.reloadGuardUsed()) {
      deps.useReloadGuard();
      deps.reload();
      return { binding, reloaded: true };
    }
  } else if (deps.reloadGuardUsed()) {
    deps.clearReloadGuard();
  }
  const entries = await deps.list();
  await deps.sweep(entries.map((entry) => entry.slot));
  return { binding, reloaded: false };
}

let boot: Promise<AccountBootResult> | null = null;
let listening = false;

/** Starts the account boot once; safe to call from mount and from the first gated command. */
export function beginAccountBoot(): Promise<AccountBootResult> {
  if (boot !== null) return boot;
  boot = runAccountBoot(realDependencies).catch((): AccountBootResult => ({ binding: null, reloaded: false }));
  void boot.then(() => {
    if (listening) return;
    listening = true;
    // A bridge without an event backend registers nothing and answers no promise.
    void Promise.resolve(
      listenForAccountsPhase((phase) => {
        if (phase === "switching") beginHostSwitching();
      }),
    ).catch(() => undefined);
  });
  return boot;
}

/** Resolves when the bind has answered (or failed); never rejects. */
export async function whenAccountsBound(): Promise<void> {
  await beginAccountBoot();
}

/** A command answered `account_switching`: the host is between accounts. */
export function noticeAccountSwitching(code: string): void {
  if (code === "account_switching") beginHostSwitching();
}
