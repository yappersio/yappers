import { invoke } from "@tauri-apps/api/core";
import type { ReactElement } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { RestoreBackupSearch, RestoreCopyKey } from "../../bridge/backend";
import { completeRestoreBackupInstall, resumeAccountBackupImport } from "../settings/accountStateExport";
import { rememberRestoreDisposition, restoreDecisionView, restoreDisposition, restoreReadGuard, restoreStepHolds } from "./restoreModel";
import { RestoreOwner } from "./RestoreOwner";
import { openRestoreAsk, restoreAskStore } from "./restoreAskStore";
import { accountSessionStorage } from "../../shared/storage/scopedStorage";
import { inboxStore, resolveInbox } from "../../app/notifications/inboxStore";
import { publishInboxEvent } from "../../app/notifications/inboxPublisher";
import { toast } from "../../shared/ui/overlay/toast";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";

const ownerTest = vi.hoisted(() => ({
  hooks: null as OwnerHooks | null,
  account: null as string | null,
  invalidate: () => {},
  confirm: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("react", async (original) => {
  const react = await original<typeof import("react")>();
  return {
    ...react,
    useState: (initial: unknown) => ownerTest.hooks ? ownerTest.hooks.state(initial) : react.useState(initial),
    useRef: (initial: unknown) => ownerTest.hooks ? ownerTest.hooks.state(() => ({ current: initial }))[0] : react.useRef(initial),
    useEffect: (effect: () => void | (() => void), deps?: readonly unknown[]) =>
      ownerTest.hooks ? ownerTest.hooks.effect(effect, deps) : react.useEffect(effect, deps),
  };
});
vi.mock("zustand", async (original) => ({
  ...await original<typeof import("zustand")>(),
  useStore: <T, R>(store: { getState(): T }, select: (state: T) => R) => select(store.getState()),
}));
vi.mock("../../state/canonical/canonicalStore", async (original) => {
  const store = await original<typeof import("../../state/canonical/canonicalStore")>();
  const getState = () => ownerTest.account === null ? store.canonicalStore.getState() : ({ loadState: { kind: "ready", snapshot: { account: {
    state: "ready", accountId: ownerTest.account, devices: { items: [] }, contacts: [],
  } } } });
  return { ...store, canonicalStore: { ...store.canonicalStore, getState }, useCanonicalStore: (select: (state: ReturnType<typeof getState>) => unknown) => select(getState()) };
});
vi.mock("../../bridge/stateEvents", async (original) => ({
  ...await original<typeof import("../../bridge/stateEvents")>(),
  listenForInvalidations: async (callback: (event: object) => void) => {
    ownerTest.invalidate = () => callback({ accountId: ownerTest.account, full: true, scopes: [] });
    return () => {};
  },
}));
vi.mock("../../i18n/I18nProvider", async (original) => {
  const { enCatalog } = await import("../../i18n/catalogs/en");
  return { ...await original<typeof import("../../i18n/I18nProvider")>(), useI18n: () => ({ messages: enCatalog }) };
});
vi.mock("../lock/useRootPassword", () => ({
  useRootPassword: () => ({ request: async () => "", prompt: null }),
}));
vi.mock("../../shared/ui/overlay/useConfirm", async (original) => ({
  ...await original<typeof import("../../shared/ui/overlay/useConfirm")>(),
  useConfirm: () => ownerTest.confirm,
}));
vi.mock("../../app/notifications/inboxPublisher", () => ({ publishInboxEvent: vi.fn() }));
vi.mock("../../app/notifications/inboxStore", async (original) => ({
  ...await original<typeof import("../../app/notifications/inboxStore")>(),
  resolveInbox: vi.fn(),
}));

/** Run the owner's real JSX selection and handlers with in-memory hook slots and no WebView. */
class OwnerHooks {
  private index = 0;
  private slots: unknown[] = [];
  private effects: (() => void)[] = [];
  private cleanup = new Map<number, () => void>();
  private owner = (RestoreOwner({ accountId: ownerTest.account! }).props as { children: [OwnerElement] }).children[0];

  state(initial: unknown) {
    const index = this.index++;
    if (!(index in this.slots)) this.slots[index] = typeof initial === "function" ? initial() : initial;
    return [this.slots[index], (value: unknown) => {
      this.slots[index] = typeof value === "function" ? value(this.slots[index]) : value;
    }] as const;
  }

  effect(effect: () => void | (() => void), deps?: readonly unknown[]) {
    const index = this.index++;
    const previous = this.slots[index] as readonly unknown[] | undefined;
    if (deps && previous?.length === deps.length && deps.every((value, i) => Object.is(value, previous[i]))) return;
    this.slots[index] = deps;
    this.effects.push(() => {
      this.cleanup.get(index)?.();
      const cleanup = effect();
      if (cleanup) this.cleanup.set(index, cleanup);
      else this.cleanup.delete(index);
    });
  }

  render(): OwnerElement | null {
    this.index = 0;
    this.effects = [];
    ownerTest.hooks = this;
    try {
      return this.owner.type(this.owner.props);
    } finally {
      ownerTest.hooks = null;
      for (const effect of this.effects) effect();
    }
  }

  unmount() { for (const cleanup of this.cleanup.values()) cleanup(); }
}

interface ViewProps {
  dismissOnly?: boolean;
  onAsk(target: { accountId: string; name: string }): Promise<unknown>;
  onClose(): void;
  onConfirm(): void;
  onDismiss(): void;
  onSkip(): void;
  onUnlock(): void;
}
type OwnerElement = ReactElement<ViewProps, ((props: ViewProps) => OwnerElement | null)>;

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

const account = "a".repeat(64);
const copyA: RestoreCopyKey = {
  owner: account, version: "7", authorDeviceId: "b".repeat(64), authorGeneration: 1, ciphertextHash: "c".repeat(64),
};
const copyB: RestoreCopyKey = { ...copyA, authorDeviceId: "d".repeat(64), ciphertextHash: "e".repeat(64) };

function review(key: RestoreCopyKey): Extract<RestoreBackupSearch, { kind: "confirm_install" }> {
  return { kind: "confirm_install", action: { kind: "install", key, token: key.ciphertextHash }, version: key.version,
    holderAccount: null, holderName: null, foundAtMs: 1, preview: null, newerKnown: null };
}

function installed(key: RestoreCopyKey): Extract<RestoreBackupSearch, { kind: "installed" }> {
  return { kind: "installed", key, version: key.version, contacts: 1, contactsWaiting: 0, contactsFailed: 0,
    spaces: 0, recordsLeft: 0, ciphertextHash: null, preferences: null, settingsSkipped: [], history: null };
}

let nativeStatus: RestoreBackupSearch;
let owner: OwnerHooks;
let call: (command: string, args?: Record<string, unknown>) => Promise<unknown>;
const foreground = { kind: "searching", foreground: true, untilMs: 100, deviceName: null, deviceSynced: false, source: null } as const;

function normalCommand(command: string): Promise<unknown> {
  switch (command) {
    case "restore_backup_search": return Promise.resolve(nativeStatus);
    case "restore_answered_friends":
    case "restore_device_review": return Promise.resolve([]);
    case "restore_backup_available": return Promise.resolve(false);
    default: return Promise.resolve(null);
  }
}

beforeEach(() => {
  ownerTest.account = account;
  ownerTest.confirm.mockReset().mockResolvedValue({ status: "cancelled" });
  const saved = new Map<string, string>();
  vi.spyOn(accountSessionStorage, "getItem").mockImplementation((key) => saved.get(key) ?? null);
  vi.spyOn(accountSessionStorage, "setItem").mockImplementation((key, value) => { saved.set(key, value); });
  vi.spyOn(toast, "show").mockReturnValue("test-toast");
  vi.spyOn(toast, "dismiss").mockImplementation(() => {});
  vi.stubGlobal("window", { setInterval: () => 1, clearInterval: () => {}, location: { reload: vi.fn() } });
  inboxStore.setState({ accountId: account, ready: true });
  vi.mocked(resolveInbox).mockClear();
  vi.mocked(publishInboxEvent).mockClear();
  nativeStatus = { kind: "none" };
  call = normalCommand;
  vi.mocked(invoke).mockReset().mockImplementation((command, args) => call(command, args as Record<string, unknown>) as Promise<never>);
  owner = new OwnerHooks();
});

afterEach(() => {
  owner.unmount();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function receive(status: RestoreBackupSearch, shown: RestoreBackupSearch = status) {
  const calls = vi.mocked(invoke).mock.calls.filter(([command]) => command === "restore_backup_search").length;
  nativeStatus = status;
  ownerTest.invalidate();
  await vi.waitFor(() => {
    expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "restore_backup_search").length).toBeGreaterThan(calls);
    expect(restoreAskStore.getState().status).toEqual(shown);
  });
  return owner.render();
}

const friend = (letter: string) => ({ accountId: letter.repeat(64), name: letter });
const offerId = (name: string) => name.toLowerCase().repeat(64);
const offer = (name: string) => ({
  outcome: "review", status: { kind: "none" }, offerId: offerId(name),
  review: { holderName: name, createdAtMs: 10, friends: [name], spaces: [], settings: 0, documents: [] },
});

it("saves Skip after closing a pending Ask and ignores its late response", async () => {
  const pendingAsk = deferred<unknown>();
  const savedSkip = deferred<null>();
  const askingStatus = { kind: "asking", holderName: "Friend", phase: "connecting" } as const;
  let attempts = 0;
  call = (command) => {
    if (command === "ask_friend_for_restore_backup") {
      nativeStatus = askingStatus;
      return pendingAsk.promise;
    }
    if (command === "skip_restore_backup_search") {
      attempts += 1;
      return attempts === 1 ? Promise.reject({ code: "backup_projection_failed" }) : savedSkip.promise;
    }
    return normalCommand(command);
  };
  nativeStatus = foreground;
  owner.render();
  await receive(foreground);
  openRestoreAsk();
  const ask = owner.render()!;
  const result = ask.props.onAsk(friend("b"));
  await receive(askingStatus);
  ask.props.onClose();

  ownerTest.confirm.mockResolvedValue({ status: "confirmed" });
  expect(owner.render()!.type.name).toBe("BackupStep");
  owner.render()!.props.onSkip();
  await vi.waitFor(() => expect(toast.show).toHaveBeenCalledWith(expect.objectContaining({ dedupeKey: "restore-confirm" })));
  expect(ownerTest.confirm).toHaveBeenCalledTimes(1);
  expect(owner.render()!.type.name).toBe("BackupStep");
  expect(restoreAskStore.getState().status).toEqual(askingStatus);
  expect(invoke).not.toHaveBeenCalledWith("note_restore_attempt", { source: null, settle: true });

  owner.render()!.props.onSkip();
  await vi.waitFor(() => expect(attempts).toBe(2));
  expect(owner.render()!.type.name).toBe("BackupStep");
  expect(invoke).not.toHaveBeenCalledWith("note_restore_attempt", { source: null, settle: true });
  nativeStatus = { kind: "ended", installed: false };
  savedSkip.resolve(null);
  await vi.waitFor(() => expect(restoreAskStore.getState().status).toEqual(nativeStatus));
  expect(owner.render()).toBeNull();
  expect(invoke).toHaveBeenCalledWith("note_restore_attempt", { source: null, settle: true });

  pendingAsk.resolve({ outcome: "needs_confirm", status: review(copyA), review: null, offerId: null });
  await result;
  expect(restoreAskStore.getState().status).toEqual(nativeStatus);
  expect(owner.render()).toBeNull();
  expect(ownerTest.confirm).toHaveBeenCalledTimes(2);
});

it.each(["Restore", "Finish import"] as const)("runs %s after closing Ask and checking Skip for an intervening copy", async (action) => {
  const pendingAsk = deferred<unknown>();
  const skipDecision = deferred<ConfirmResult<unknown>>();
  const askingStatus = { kind: "asking", holderName: "Friend", phase: "connecting" } as const;
  const decisionFor = action === "Restore" ? review : installed;
  call = (command, args) => {
    if (command === "ask_friend_for_restore_backup") {
      nativeStatus = askingStatus;
      return pendingAsk.promise;
    }
    if (command === "confirm_restore_backup") {
      if ((args?.action as { kind: string }).kind === "install") {
        nativeStatus = installed(copyB);
        return Promise.resolve(nativeStatus);
      }
      return Promise.resolve({ ...installed(copyB), ciphertextHash: copyB.ciphertextHash });
    }
    if (command === "finish_account_backup_import") {
      nativeStatus = { ...installed(copyB), key: null };
      return Promise.resolve(null);
    }
    return normalCommand(command);
  };
  nativeStatus = foreground;
  owner.render();
  await receive(foreground);
  openRestoreAsk();
  const ask = owner.render()!;
  const result = ask.props.onAsk(friend("b"));
  await receive(askingStatus);
  ask.props.onClose();

  ownerTest.confirm.mockReturnValueOnce(skipDecision.promise);
  owner.render()!.props.onSkip();
  expect(ownerTest.confirm).toHaveBeenCalledTimes(1);
  nativeStatus = decisionFor(copyA);
  skipDecision.resolve({ status: "confirmed" });
  await vi.waitFor(() => expect(restoreAskStore.getState().status).toEqual(decisionFor(copyA)));
  const firstDecision = owner.render()!;
  expect(firstDecision.type.name).toBe("RestoreDecisionDialog");
  expect(invoke).not.toHaveBeenCalledWith("skip_restore_backup_search");

  await receive(decisionFor(copyB));
  firstDecision.props.onConfirm();
  await receive(decisionFor(copyB));
  expect(vi.mocked(invoke).mock.calls.filter(([command]) =>
    command === "confirm_restore_backup" || command === "finish_account_backup_import")).toEqual([]);

  owner.render()!.props.onConfirm();
  await vi.waitFor(() => expect(restoreDisposition(copyB)).toBe("finished"));
  expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "confirm_restore_backup")).toEqual([
    ...(action === "Restore" ? [["confirm_restore_backup", { action: review(copyB).action, rootPassword: undefined }]] : []),
    ["confirm_restore_backup", { action: { kind: "apply", key: copyB }, rootPassword: undefined }],
  ]);
  expect(invoke).toHaveBeenCalledWith("finish_account_backup_import", { accountId: account, ciphertextHash: copyB.ciphertextHash });
  expect(restoreDisposition(copyA)).toBeNull();

  pendingAsk.resolve({ outcome: "needs_confirm", status: review(copyA), review: null, offerId: null });
  await result;
  expect(restoreAskStore.getState().status).toEqual(nativeStatus);
  expect(owner.render()).toBeNull();
  expect(invoke).not.toHaveBeenCalledWith("skip_restore_backup_search");
});

it.each([false, true])("keeps exclusive ownership of a closed request until decline is acknowledged (B early: %s)", async (earlyB) => {
  const a = deferred<unknown>();
  const b = deferred<unknown>();
  const decline = deferred<null>();
  let nativeOffer: string | null = null;
  const declined: (string | null)[] = [];
  const merged: (string | null)[] = [];
  call = async (command, args) => {
    if (command === "ask_friend_for_restore_backup") {
      const result = await (args?.accountId === friend("b").accountId ? a.promise : b.promise) as ReturnType<typeof offer>;
      nativeOffer = result.review.holderName;
      return result;
    }
    if (command === "decline_friend_backup") {
      expect(args).toEqual({ offerId: offerId("A") });
      declined.push(nativeOffer);
      await decline.promise;
      nativeOffer = null;
      return null;
    }
    if (command === "merge_friend_backup") {
      expect(args).toEqual({ offerId: offerId("B") });
      merged.push(nativeOffer);
      return { contacts: 0, contactsWaiting: 0, contactsFailed: 0, spaces: 0, settings: 0, settingsSkipped: [], preferences: null };
    }
    return normalCommand(command);
  };
  owner.render();
  openRestoreAsk();
  const first = owner.render()!;
  const asked = first.props.onAsk(friend("b"));
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("ask_friend_for_restore_backup", expect.objectContaining({ accountId: friend("b").accountId })));
  first.props.onClose();
  openRestoreAsk();
  if (earlyB) b.resolve(offer("B"));
  void owner.render()!.props.onAsk(friend("c"));
  await Promise.resolve();
  await Promise.resolve();
  expect(vi.mocked(invoke).mock.calls.filter(([name]) => name === "ask_friend_for_restore_backup")).toHaveLength(1);
  a.resolve(offer("A"));
  await vi.waitFor(() => expect(declined).toEqual(["A"]));
  expect(ownerTest.confirm).not.toHaveBeenCalled();
  await owner.render()!.props.onAsk(friend("c"));
  expect(nativeOffer).toBe("A");
  decline.resolve(null);
  await asked;
  ownerTest.confirm.mockImplementation(async (request: ConfirmRequest<unknown>) => {
    expect((request.details as ReactElement<{ review: { holderName: string } }>).props.review.holderName).toBe("B");
    const result = await request.action!(new AbortController().signal);
    return result.ok ? { status: "confirmed", value: result.value } : { status: "cancelled" };
  });
  const askingB = owner.render()!.props.onAsk(friend("c"));
  if (!earlyB) b.resolve(offer("B"));
  await askingB;
  expect(declined).toEqual(["A"]);
  expect(merged).toEqual(["B"]);
});

it("keeps B out of A's confirmation until the native merge has settled", async () => {
  const closed = deferred<ConfirmResult<unknown>>();
  const nativeMerge = deferred<unknown>();
  const confirmations: ConfirmRequest<unknown>[] = [];
  const merged: string[] = [];
  const declined: string[] = [];
  let nativeOffer = "";
  ownerTest.confirm.mockImplementation((request: ConfirmRequest<unknown>) => {
    confirmations.push(request);
    return closed.promise;
  });
  call = (command, args) => {
    if (command === "ask_friend_for_restore_backup") {
      nativeOffer = args?.accountId === friend("b").accountId ? "A" : "B";
      return Promise.resolve(offer(nativeOffer));
    }
    if (command === "merge_friend_backup") {
      expect(args).toEqual({ offerId: offerId("A") });
      merged.push(nativeOffer);
      return nativeMerge.promise;
    }
    if (command === "decline_friend_backup") {
      expect(args).toEqual({ offerId: offerId("B") });
      declined.push(nativeOffer);
    }
    return normalCommand(command);
  };
  owner.render();
  openRestoreAsk();
  const a = owner.render()!.props.onAsk(friend("b"));
  await vi.waitFor(() => expect(confirmations).toHaveLength(1));
  expect((confirmations[0].details as ReactElement<{ review: { holderName: string } }>).props.review.holderName).toBe("A");
  openRestoreAsk();
  await expect(owner.render()!.props.onAsk(friend("c"))).resolves.toEqual({ busy: true });
  void confirmations[0].action!(new AbortController().signal);
  closed.resolve({ status: "cancelled" });
  await expect(owner.render()!.props.onAsk(friend("c"))).resolves.toEqual({ busy: true });
  nativeMerge.resolve({ contacts: 0, spaces: 0, settings: 0, preferences: null, settingsSkipped: [] });
  await a;
  await owner.render()!.props.onAsk(friend("c"));
  expect((confirmations[1].details as ReactElement<{ review: { holderName: string } }>).props.review.holderName).toBe("B");
  expect(merged).toEqual(["A"]);
  expect(declined).toEqual(["B"]);
});

it("sends the displayed offer ID for a stale merge and for its cleanup", async () => {
  let nativeOffer = "B";
  call = (command, args) => {
    if (command === "ask_friend_for_restore_backup") return Promise.resolve(offer(nativeOffer));
    if (command === "decline_friend_backup" || command === "merge_friend_backup") {
      expect(args).toEqual({ offerId: offerId("B") });
      return Promise.reject({ code: "account_import_selection_changed" });
    }
    return normalCommand(command);
  };
  ownerTest.confirm.mockImplementation(async (request: ConfirmRequest<unknown>) => {
    expect((request.details as ReactElement<{ review: { offerId: string } }>).props.review.offerId).toBe(offerId("B"));
    // The original page's response arrives after the reloaded page received its preview.
    nativeOffer = "A";
    expect(await request.action!(new AbortController().signal)).toMatchObject({ ok: false });
    return { status: "cancelled" };
  });
  owner.render();
  openRestoreAsk();
  await owner.render()!.props.onAsk(friend("c"));
  expect(nativeOffer).toBe("A");
  expect(invoke).toHaveBeenCalledWith("merge_friend_backup", { offerId: offerId("B") });
  expect(invoke).toHaveBeenCalledWith("decline_friend_backup", { offerId: offerId("B") });
});

it("shows the retained review after deferring a direct friend's answer", async () => {
  const bob = { ...review(copyB), holderAccount: friend("b").accountId };
  nativeStatus = bob;
  call = (command, args) => {
    if (command !== "confirm_restore_backup") return normalCommand(command);
    expect(args?.action).toEqual({ ...bob.action, kind: "defer" });
    nativeStatus = review(copyA);
    return Promise.resolve(nativeStatus);
  };
  owner.render();
  openRestoreAsk();
  (await receive(bob))!.props.onDismiss();
  await vi.waitFor(() => expect(restoreAskStore.getState().status).toEqual(review(copyA)));
  expect(owner.render()?.type.name).toBe("RestoreDecisionDialog");
  expect(restoreDisposition(copyB)).toBe("deferred");
  expect(invoke).not.toHaveBeenCalledWith("skip_restore_backup_search");
});

it("defers a foreground review without settling and reopens the same token", async () => {
  nativeStatus = foreground;
  owner.render();
  await receive(foreground);
  openRestoreAsk();
  const decision = (await receive(review(copyA)))!;
  expect(decision.type.name).toBe("RestoreDecisionDialog");
  decision.props.onDismiss();
  expect(restoreDisposition(copyA)).toBe("deferred");
  expect(invoke).not.toHaveBeenCalledWith("note_restore_attempt", { source: null, settle: true });
  owner.unmount();
  owner = new OwnerHooks();
  owner.render();
  await receive(review(copyA));
  expect(owner.render()).toBeNull();
  openRestoreAsk();
  const reopened = owner.render()!;
  expect(reopened.type.name).toBe("RestoreDecisionDialog");
  call = (command) => {
    if (command === "confirm_restore_backup") {
      nativeStatus = { kind: "searching", untilMs: 100, foreground: false, deviceName: null, deviceSynced: false, source: null };
      return Promise.resolve(nativeStatus);
    }
    return normalCommand(command);
  };
  reopened.props.onConfirm();
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("confirm_restore_backup", { action: review(copyA).action, rootPassword: undefined }));
});

it("keeps a rejected review token out of the dialog even when polling returns the same preview", async () => {
  nativeStatus = review(copyA);
  call = (command) => command === "confirm_restore_backup" ? Promise.resolve({ kind: "changed" }) : normalCommand(command);
  owner.render();
  openRestoreAsk();
  (await receive(review(copyA)))!.props.onConfirm();
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("confirm_restore_backup", { action: review(copyA).action, rootPassword: undefined }));
  await receive(review(copyA), { kind: "changed" });
  openRestoreAsk();
  expect(owner.render()!.type.name).not.toBe("RestoreDecisionDialog");
  expect(toast.show).toHaveBeenCalledWith(expect.objectContaining({ dedupeKey: "restore-search-retry" }));
  expect(toast.dismiss).not.toHaveBeenCalled();
  expect((await receive(review(copyB)))!.type.name).toBe("RestoreDecisionDialog");
});

it("lets the foreground fetch wait without asking for fresh-start consent", async () => {
  nativeStatus = foreground;
  owner.render();
  await receive(foreground);
  const fetch = { kind: "needs_unlock", action: { kind: "fetch", target: "d".repeat(64) } } as const;
  let attempts = 0;
  call = (command) => {
    if (command !== "confirm_restore_backup") return normalCommand(command);
    attempts += 1;
    return attempts === 1 ? Promise.resolve(fetch) : Promise.reject({ code: "device_admin_unavailable" });
  };
  const shown = (await receive(fetch))!;
  expect(shown.props.dismissOnly).toBe(true);
  shown.props.onUnlock();
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("confirm_restore_backup", { action: fetch.action, rootPassword: undefined }));
  await receive(fetch);
  owner.render()!.props.onSkip();
  expect(owner.render()).toBeNull();
  const retry = vi.mocked(toast.show).mock.calls.find(([options]) => options.dedupeKey === "restore-search-retry")?.[0].action;
  expect(retry).toBeDefined();
  retry!.onAction();
  await vi.waitFor(() => expect(attempts).toBe(2));
  await receive(fetch);
  expect(owner.render()).toBeNull();
  expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "confirm_restore_backup"))
    .toEqual(Array.from({ length: 2 }, () => ["confirm_restore_backup", { action: fetch.action, rootPassword: undefined }]));
  expect(invoke).not.toHaveBeenCalledWith("skip_restore_backup_search");
  expect(ownerTest.confirm).not.toHaveBeenCalled();
});

it("retires a dismissed fetch cue when another holder replaces its target", async () => {
  const fetchA = { kind: "needs_unlock", action: { kind: "fetch", target: "d".repeat(64) } } as const;
  const fetchB = { kind: "needs_unlock", action: { kind: "fetch", target: "e".repeat(64) } } as const;
  nativeStatus = foreground;
  owner.render();
  await receive(foreground);
  (await receive(fetchA))!.props.onSkip();
  expect(owner.render()).toBeNull();
  const retryCues = () => vi.mocked(toast.show).mock.calls
    .map(([options]) => options)
    .filter((options) => options.dedupeKey === "restore-search-retry");
  const oldRetry = retryCues()[0].action!;
  expect(await receive(fetchB)).toBeNull();
  call = (command) => command === "confirm_restore_backup" ? Promise.resolve(fetchB) : normalCommand(command);

  oldRetry.onAction();
  await new Promise<void>((resolve) => setTimeout(resolve, 0));
  expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "confirm_restore_backup")).toEqual([]);
  expect(toast.dismiss).toHaveBeenCalledWith("test-toast");
  expect(retryCues()).toHaveLength(2);

  retryCues()[1].action!.onAction();
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("confirm_restore_backup", {
    action: fetchB.action, rootPassword: undefined,
  }));
  expect(invoke).not.toHaveBeenCalledWith("skip_restore_backup_search");
});

it("drives the active owner through deferral, remount, an exact retry and a late account read", async () => {
  nativeStatus = foreground;
  owner.render();
  await receive(foreground);
  openRestoreAsk();
  const first = (await receive(review(copyA)))!;
  expect(first.type.name).toBe("RestoreDecisionDialog");
  expect(publishInboxEvent).toHaveBeenCalledTimes(1);
  first.props.onDismiss();
  expect(restoreDisposition(copyA)).toBe("deferred");
  const inboxFor = (key: RestoreCopyKey) =>
    `backup-found:${key.owner}:${key.version}:${key.authorDeviceId}:${key.authorGeneration}:${key.ciphertextHash}`;
  expect(resolveInbox).toHaveBeenCalledWith({ resolvedStatuses: new Set([inboxFor(copyA)]) });

  owner.unmount();
  owner = new OwnerHooks();
  owner.render();
  await receive(review(copyA));
  expect(owner.render()).toBeNull();
  const second = (await receive(review(copyB)))!;
  expect(second.type.name).toBe("RestoreDecisionDialog");
  expect(publishInboxEvent).toHaveBeenLastCalledWith(account, expect.objectContaining({ id: inboxFor(copyB) }));
  const ack = deferred<null>();
  let finishes = 0;
  call = (command, args) => {
    if (command === "confirm_restore_backup" && (args?.action as { kind: string }).kind === "install") {
      nativeStatus = installed(copyB);
      return Promise.resolve(nativeStatus);
    }
    if (command === "confirm_restore_backup") return Promise.resolve({ ...installed(copyB), ciphertextHash: copyB.ciphertextHash });
    if (command === "finish_account_backup_import") {
      finishes += 1;
      return finishes === 1 ? Promise.reject({ code: "account_import_selection_changed" }) : ack.promise;
    }
    return normalCommand(command);
  };
  second.props.onConfirm();
  await vi.waitFor(() => expect(toast.show).toHaveBeenCalledWith(expect.objectContaining({ dedupeKey: "restore-confirm" })));
  expect(restoreDisposition(copyB)).toBeNull();
  expect(resolveInbox).not.toHaveBeenCalledWith({ resolvedStatuses: new Set([inboxFor(copyB)]) });
  expect((await receive(installed(copyB)))!.type.name).toBe("RestoreDecisionDialog");
  owner.render()!.props.onConfirm();
  await vi.waitFor(() => expect(finishes).toBe(2));
  expect(restoreDisposition(copyB)).toBeNull();
  nativeStatus = { ...installed(copyB), key: null };
  ack.resolve(null);
  await vi.waitFor(() => expect(restoreDisposition(copyB)).toBe("finished"));
  expect(resolveInbox).toHaveBeenCalledWith({ resolvedStatuses: new Set([inboxFor(copyB)]) });
  expect(vi.mocked(invoke).mock.calls.filter(([name]) => name === "confirm_restore_backup")).toEqual([
    ["confirm_restore_backup", { action: review(copyB).action, rootPassword: undefined }],
    ["confirm_restore_backup", { action: { kind: "apply", key: copyB }, rootPassword: undefined }],
    ["confirm_restore_backup", { action: { kind: "apply", key: copyB }, rootPassword: undefined }],
  ]);
  expect(vi.mocked(invoke).mock.calls.filter(([name]) => name === "finish_account_backup_import")).toEqual(
    Array.from({ length: 2 }, () => ["finish_account_backup_import", { accountId: account, ciphertextHash: copyB.ciphertextHash }]));

  const late = deferred<RestoreBackupSearch>();
  const reading = deferred<null>();
  call = (command) => {
    if (command !== "restore_backup_search") return normalCommand(command);
    reading.resolve(null);
    return late.promise;
  };
  ownerTest.invalidate();
  await reading.promise;
  ownerTest.account = "f".repeat(64);
  late.resolve(review(copyA));
  await late.promise;
  await Promise.resolve();
  expect(restoreAskStore.getState().status).toEqual(nativeStatus);
  expect(restoreDisposition(copyA)).toBe("deferred");
});

it("defers one review across a remount, then retries an exact finish for a copy with the same counter", async () => {
  const saved = new Map<string, string>();
  const session = () => ({
    getItem: (key: string) => saved.get(key) ?? null,
    setItem: (key: string, value: string) => { saved.set(key, value); },
  });
  expect(restoreStepHolds({ kind: "searching", foreground: true, untilMs: 100 })).toBe(true);
  expect(restoreStepHolds(review(copyA))).toBe(true);
  expect(restoreDecisionView(review(copyA), false)).toBe("review");
  rememberRestoreDisposition(copyA, "deferred", session());
  const remounted = session();
  expect(restoreDecisionView(review(copyA), restoreDisposition(copyA, remounted) !== null)).toBeNull();
  expect(restoreDecisionView(review(copyB), restoreDisposition(copyB, remounted) !== null)).toBe("review");
  expect(restoreDecisionView(installed(copyB), restoreDisposition(copyB, remounted) !== null)).toBe("finish");

  const delivery = { ...installed(copyB), ciphertextHash: copyB.ciphertextHash };
  vi.mocked(invoke).mockReset().mockResolvedValueOnce(delivery).mockRejectedValueOnce({ code: "account_import_selection_changed" })
    .mockResolvedValueOnce(delivery).mockResolvedValueOnce(null);
  await expect(completeRestoreBackupInstall(account, installed(copyB))).rejects.toMatchObject({ code: "account_import_selection_changed" });
  expect(restoreDisposition(copyB, remounted)).toBeNull();
  await expect(completeRestoreBackupInstall(account, installed(copyB))).resolves.toMatchObject({ kind: "finished", reload: false });
  expect(invoke).toHaveBeenNthCalledWith(1, "confirm_restore_backup", { action: { kind: "apply", key: copyB }, rootPassword: undefined });
  expect(invoke).toHaveBeenLastCalledWith("finish_account_backup_import", { accountId: account, ciphertextHash: copyB.ciphertextHash });
});

it("joins concurrent attempts for one copy and keeps partial history pending", async () => {
  const history = { parts: 2, entries: 10, imported: 6, refused: 1, incomplete: true };
  let deliver!: (value: unknown) => void;
  vi.mocked(invoke).mockReset().mockReturnValueOnce(new Promise((resolve) => { deliver = resolve; }));
  const first = completeRestoreBackupInstall(account, installed(copyB));
  expect(completeRestoreBackupInstall(account, installed(copyB))).toBe(first);
  await expect(completeRestoreBackupInstall(account, installed(copyA))).rejects.toMatchObject({ code: "account_import_selection_changed" });
  await expect(resumeAccountBackupImport(account, "")).resolves.toEqual({ kind: "failed", code: "account_import_file_changed" });
  deliver({ ...installed(copyB), history });
  await expect(first).resolves.toEqual({ kind: "incomplete", history });
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("ignores an old status and a late delivery after the account changes", async () => {
  let active = account;
  const current = () => active === account;
  const guard = restoreReadGuard(current);
  const beforeCommand = guard.read();
  guard.supersede();
  expect(beforeCommand()).toBe(false);
  const beforeSwitch = guard.read();
  let deliver!: (value: unknown) => void;
  vi.mocked(invoke).mockReset().mockReturnValueOnce(new Promise((resolve) => { deliver = resolve; }));
  const finishing = completeRestoreBackupInstall(account, installed(copyB), undefined, current);
  active = "f".repeat(64);
  deliver({ ...installed(copyB), ciphertextHash: copyB.ciphertextHash });
  expect(beforeSwitch()).toBe(false);
  await expect(finishing).resolves.toEqual({ kind: "cancelled" });
  expect(invoke).toHaveBeenCalledTimes(1);
});
