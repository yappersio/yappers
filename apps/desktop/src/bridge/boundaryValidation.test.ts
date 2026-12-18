import { friendFixture, snapshotFixture } from "./boundaryValidation.fixtures";
import { parseAppSnapshot } from "./snapshotDto";
import { parseContact } from "./contactDto";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { askFriendForRestoreBackup, confirmRestoreBackup, getAppSnapshot, getConversationPage, restoreBackupSearch } from "./backend";
import { blockContact, requestFriend } from "./contactsBridge";
import { listenForInvalidations, parseInvalidation } from "./stateEvents";
// @ts-expect-error The headless preview backend is a plain JavaScript fixture.
import { createRestoreBackend, readRestoreParams } from "../../e2e/preview/restore-backend.mjs";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
beforeEach(() => { vi.resetAllMocks(); });
afterEach(() => { vi.restoreAllMocks(); });

const restoreKey = { owner: "1".repeat(64), version: "7", authorDeviceId: "2".repeat(64),
  authorGeneration: null, ciphertextHash: "3".repeat(64) };
const reviewAction = { kind: "install", key: restoreKey, token: "4".repeat(64) };
const reviewed = { kind: "confirm_install", version: "7", holderAccount: null, holderName: null,
  foundAtMs: 10, newerKnown: "8", preview: { createdAtMs: null, contacts: 2, spaces: 3 }, action: reviewAction };
const installed = { kind: "installed", key: restoreKey, version: "7", contacts: 2, contactsWaiting: 0,
  contactsFailed: 0, spaces: 3, recordsLeft: 0, ciphertextHash: null,
  preferences: null, settingsSkipped: [], history: null };
const invalidBridge = { code: "bridge_validation_failed" };

it("keeps an incomplete secondary request distinct from the installed primary", async () => {
  const response = { outcome: "incomplete", status: installed, review: null };
  vi.mocked(invoke).mockResolvedValueOnce({ ...response, offerId: null });
  await expect(askFriendForRestoreBackup({ code: "test" })).resolves.toEqual(response);
});

it("validates the exact actionable review on polls and nested direct asks", async () => {
  const envelope = { outcome: "needs_confirm", status: reviewed, review: null, offerId: null };
  vi.mocked(invoke).mockResolvedValueOnce(envelope);
  await expect(askFriendForRestoreBackup({ code: "test" })).resolves.toEqual({
    outcome: "needs_confirm", status: reviewed, review: null,
  });
  for (const value of [null, { kind: "needs_unlock" }, { kind: "failed", token: "x" },
    { kind: "needs_unlock", action: { kind: "fetch", target: null } },
    { ...reviewed, action: { ...reviewAction, token: "A".repeat(64) } },
    { ...reviewed, version: "8" }, { ...reviewed, newerKnown: "18446744073709551616" },
    { ...reviewed, preview: { ...reviewed.preview, contacts: -1 } },
    { ...installed, key: { ...restoreKey, authorGeneration: 0 } },
    { ...installed, key: { ...restoreKey, version: "07" } },
    { ...installed, ciphertextHash: restoreKey.ciphertextHash }, { ...installed, preferences: {} }]) {
    vi.mocked(invoke).mockResolvedValueOnce(value);
    await expect(restoreBackupSearch()).rejects.toMatchObject(invalidBridge);
    vi.mocked(invoke).mockResolvedValueOnce({ ...envelope, status: value });
    await expect(askFriendForRestoreBackup({ code: "test" })).rejects.toMatchObject(invalidBridge);
  }
});

it("accepts preview ask responses and requires the current offer ID on both actions", async () => {
  for (const scenario of ["?backupMerge=review", "?backupMerge=nothing", "?restoreAsk=unreachable"]) {
    const backend = createRestoreBackend({ params: readRestoreParams(`${scenario}&askPhaseMs=0`), world: {} });
    vi.mocked(invoke).mockImplementation((command, args) => backend.invoke(command, args ?? {}));
    const first = await askFriendForRestoreBackup({ code: "test" });
    if (first.review === null) {
      expect(first.outcome).toBe("unreachable");
      continue;
    }
    const second = await askFriendForRestoreBackup({ code: "test" });
    const { offerId } = second.review!;
    expect(first.review.offerId).not.toBe(offerId);
    await expect(backend.invoke("merge_friend_backup", { offerId: first.review.offerId }))
      .rejects.toMatchObject({ code: "account_import_selection_changed" });
    await expect(backend.invoke("decline_friend_backup", { offerId: first.review.offerId }))
      .rejects.toMatchObject({ code: "account_import_selection_changed" });
    await expect(backend.invoke("merge_friend_backup", { offerId })).resolves.toMatchObject({ contacts: 1 });
    const third = await askFriendForRestoreBackup({ code: "test" });
    await expect(backend.invoke("decline_friend_backup", { offerId: third.review!.offerId })).resolves.toBeNull();
    await expect(backend.invoke("merge_friend_backup", { offerId: third.review!.offerId }))
      .rejects.toMatchObject({ code: "account_import_selection_changed" });
  }
});

it("reads current recovery preview statuses and runs the reviewed install and finish flow", async () => {
  const backend = createRestoreBackend({ params: readRestoreParams("?restore=searching"), world: {
    snapshot: { account: { accountId: restoreKey.owner, devices: { items: [] } } },
  } });
  vi.mocked(invoke).mockImplementation((command, args) => backend.invoke(command, args ?? {}));
  for (const [preview, kind] of [
    ["searching", "searching"], ["found", "found"], ["needs_unlock", "needs_unlock"], ["installed", "installed"],
    ["confirm", "confirm_install"], ["confirm_unread", "confirm_install"], ["confirm_older", "confirm_install"],
    ["asking", "asking"], ["ended", "ended"],
  ]) {
    backend.set(preview);
    await expect(restoreBackupSearch()).resolves.toMatchObject({ kind });
  }

  backend.set("confirm_older");
  const copy = await restoreBackupSearch();
  if (copy.kind !== "confirm_install") throw new Error("Expected a preview review");
  await expect(confirmRestoreBackup({ ...copy.action, token: "0".repeat(64) })).resolves.toEqual({ kind: "changed" });
  await expect(confirmRestoreBackup(copy.action)).resolves.toMatchObject({ kind: "installed", key: copy.action.key, ciphertextHash: null });
  expect(backend.handles("finish_account_backup_import")).toBe(true);
  await expect(backend.invoke("finish_account_backup_import", { accountId: restoreKey.owner, ciphertextHash: copy.action.key.ciphertextHash }))
    .rejects.toMatchObject({ code: "account_import_selection_changed" });
  await expect(confirmRestoreBackup({ kind: "apply", key: copy.action.key })).resolves
    .toMatchObject({ kind: "installed", key: copy.action.key, ciphertextHash: copy.action.key.ciphertextHash });
  await expect(restoreBackupSearch()).resolves.toMatchObject({ kind: "installed", key: copy.action.key, ciphertextHash: null });
  await expect(backend.invoke("finish_account_backup_import", { accountId: restoreKey.owner, ciphertextHash: copy.action.key.ciphertextHash }))
    .resolves.toBeNull();
  await expect(restoreBackupSearch()).resolves.toMatchObject({ kind: "installed", key: null, ciphertextHash: null });

  backend.set("needs_unlock");
  const locked = await restoreBackupSearch();
  if (locked.kind !== "needs_unlock" || locked.action.kind !== "fetch") throw new Error("Expected a preview fetch");
  await expect(confirmRestoreBackup(locked.action)).resolves.toMatchObject({ kind: "installed", ciphertextHash: null });
});

it("rejects missing, malformed and unexpected direct-ask offer IDs", async () => {
  const review = { holderName: null, createdAtMs: null, friends: [], spaces: [], settings: 0, documents: [] };
  const envelope = { outcome: "review", status: { kind: "none" }, review };
  const offerId = "a".repeat(64);
  vi.mocked(invoke).mockResolvedValueOnce({ ...envelope, offerId });
  await expect(askFriendForRestoreBackup({ code: "test" })).resolves.toMatchObject({ review: { ...review, offerId } });
  for (const value of [envelope, { ...envelope, offerId: "short" }, { ...envelope, offerId: null },
    { ...envelope, outcome: "unreachable", review: null, offerId }]) {
    vi.mocked(invoke).mockResolvedValueOnce(value);
    await expect(askFriendForRestoreBackup({ code: "test" })).rejects.toMatchObject(invalidBridge);
  }
});

it("never accepts another author's settings or a finish hash for partial history", async () => {
  const action = { kind: "apply", key: restoreKey } as const;
  const delivered = { ...installed, ciphertextHash: restoreKey.ciphertextHash,
    preferences: { language: "tr", theme: "dark", documents: [{ key: "appearance", value: "{}" }] } };
  const history = { parts: 2, entries: 3, imported: 2, refused: 1, incomplete: true };
  for (const value of [installed, { ...delivered, key: { ...restoreKey, authorDeviceId: "a".repeat(64) } },
    { ...delivered, ciphertextHash: "b".repeat(64) }, { ...delivered, history },
    { ...delivered, preferences: { ...delivered.preferences, documents: [{ key: "appearance", value: 1 }] } }]) {
    vi.mocked(invoke).mockResolvedValueOnce(value);
    await expect(confirmRestoreBackup(action)).rejects.toMatchObject(invalidBridge);
  }
  for (const value of [delivered, { ...installed, history }, { kind: "changed" }]) {
    vi.mocked(invoke).mockResolvedValueOnce(value);
    await expect(confirmRestoreBackup(action)).resolves.toEqual(value);
  }
});

it.each([null, [], {}, { account: null }, { account: { state: "unknown" } }])(
  "rejects malformed snapshots at IPC with a bridge error: %j", async (value) => {
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(getAppSnapshot()).rejects.toMatchObject({ code: "bridge_validation_failed" });
  },
);

it("validates contact command snapshots and friend control responses", async () => {
  vi.mocked(invoke).mockResolvedValue({ account: { state: "ready", contacts: [{}] } });
  await expect(blockContact("a".repeat(64))).rejects.toMatchObject({ code: "bridge_validation_failed" });
  vi.mocked(invoke).mockResolvedValue({ snapshot: null });
  await expect(requestFriend("invite", "name")).rejects.toMatchObject({ code: "bridge_validation_failed" });
});

it("accepts a friend request response, which has no delivery or packet id", async () => {
  vi.mocked(invoke).mockResolvedValue({ ...friendFixture, deliveryId: null, packetId: null });
  await expect(requestFriend("invite", "name")).resolves.toMatchObject({ deliveryId: null, packetId: null });
  vi.mocked(invoke).mockResolvedValue({ ...friendFixture, deliveryId: null, packetId: "nope" });
  await expect(requestFriend("invite", "name")).rejects.toMatchObject({ code: "bridge_validation_failed" });
});

it("drops malformed invalidations while delivering valid events and preserving unsubscribe", async () => {
  const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
  let accept!: (event: { payload: unknown }) => void;
  const stop = vi.fn();
  vi.mocked(listen).mockImplementation(async (_name, callback) => {
    accept = ({ payload }) => callback({ payload, event: "app-state-changed", id: 1 });
    return stop;
  });
  const received = vi.fn();
  const unsubscribe = await listenForInvalidations(received);
  const event = { revision: 1, accountId: null, sessionId: 1, full: false, fullCause: null, scopes: [{ kind: "account" }] };
  for (const payload of [null, {}, { ...event, revision: -1 },
    { ...event, sessionId: NaN }, { ...event, fullCause: "command" }]) accept({ payload });
  expect(received).not.toHaveBeenCalled();
  expect(consoleError).toHaveBeenCalledTimes(5);
  accept({ payload: event });
  expect(received).toHaveBeenCalledExactlyOnceWith(event);
  unsubscribe();
  expect(stop).toHaveBeenCalledOnce();
});

const contact = { accountId: "d".repeat(64), state: "pending", requestId: "e".repeat(32),
  profile: { displayName: "", about: null, status: null, hasAvatar: false, photoHash: null,
    banner: null, automated: false, revision: null }, canAccept: true, canIgnore: true, canBlock: true };

it("accepts native contact request ids and nullable profile fields", () => {
  expect(parseContact(contact)).toEqual(contact);
});

it.each(["accountId", "state", "requestId", "profile", "canAccept", "canIgnore", "canBlock"])(
  "rejects contact missing %s", (field) => {
    const invalid: Record<string, unknown> = { ...contact };
    delete invalid[field];
    expect(() => parseContact(invalid)).toThrow();
  },
);

it("rejects fields native never sends and accepts the ones it leaves out", () => {
  const recovering = { ...snapshotFixture.account, mailboxRecovery: { retrying: true, reason: null } };
  expect(parseAppSnapshot({ ...snapshotFixture, account: recovering }).account).toEqual(recovering);
  for (const value of [{ ...snapshotFixture, extra: 1 },
    { ...snapshotFixture, account: { ...recovering, extra: 1 } },
    { ...snapshotFixture, account: { ...snapshotFixture.account, restoreStatus: null } },
    { ...snapshotFixture, backend: { ...snapshotFixture.backend, extra: 1 } }]) {
    expect(() => parseAppSnapshot(value)).toThrow();
  }
  expect(() => parseContact({ ...contact, extra: 1 })).toThrow();
  expect(() => parseContact({ ...contact, profile: { ...contact.profile, extra: 1 } })).toThrow();
  expect(() => parseContact({ ...contact, profile: { ...contact.profile, automated: undefined } })).toThrow();
  expect(() => parseContact({ ...contact, profile: { ...contact.profile, automated: "yes" } })).toThrow();
  // docs/design/bot-mcp.md 5.8: the AI-operated flag is optional and boolean.
  const operated = { ...contact, profile: { ...contact.profile, automated: true, aiOperated: true } };
  expect(parseContact(operated).profile?.aiOperated).toBe(true);
  expect(() => parseContact({ ...contact, profile: { ...contact.profile, aiOperated: "yes" } })).toThrow();
});

it("validates nested ready-account data and optional device flags", () => {
  const device = { deviceId: "b".repeat(64), deviceGeneration: 1, status: "active", isLocal: true,
    irohEndpointId: null, name: null, platform: null, addedAtMs: 0, lastActiveAtMs: null,
    unused: false, unseenSinceRestore: false, inactive: false };
  const account = { ...snapshotFixture.account, contacts: [contact],
    profile: { ...contact.profile, revision: 0 }, devices: { manifestId: "c".repeat(64), items: [device] },
    pairingApproval: { sessionId: "e".repeat(32), words: ["merge", "live", "lumber", "hard"],
      candidates: null,
      accountId: "a".repeat(64), displayName: "Alice", expiresAtMs: 1, confirmed: true },
    pairingInvitation: { sessionId: "e".repeat(32), state: "shown", pairingCode: "hubjoin:ybndrfg8", shortCode: "4XH2K-9MQ7R",
      expiresAtMs: 1, errorCode: null } };
  const value = { ...snapshotFixture, account };
  expect(parseAppSnapshot(value)).toEqual(value);
  expect(() => parseAppSnapshot({ ...value,
    account: { ...account, pairingApproval: { ...account.pairingApproval, words: ["one"] } } })).toThrow();
  // A picker gets seven candidates and never the four words beside them.
  const picker = { ...account.pairingApproval, words: null,
    candidates: ["hard", "across", "live", "acoustic", "merge", "action", "lumber"] };
  expect(parseAppSnapshot({ ...value, account: { ...account, pairingApproval: picker } }))
    .toEqual({ ...value, account: { ...account, pairingApproval: picker } });
  expect(() => parseAppSnapshot({ ...value,
    account: { ...account, pairingApproval: { ...picker, words: ["merge", "live", "lumber", "hard"] } } })).toThrow();
  expect(() => parseAppSnapshot({ ...value,
    account: { ...account, pairingApproval: { ...picker, candidates: ["hard"] } } })).toThrow();
  expect(() => parseAppSnapshot({ ...value,
    account: { ...account, pairingInvitation: { ...account.pairingInvitation, state: "waiting" } } })).toThrow();
  for (const patch of [{ contacts: [{}] }, { profile: { ...account.profile, revision: null } },
    { devices: { ...account.devices, items: [{ ...device, deviceGeneration: 0 }] } },
    { devices: { ...account.devices, items: [{ ...device, inactive: "yes" }] } },
    { devices: { ...account.devices, items: [{ ...device, lastActiveAtMs: NaN }] } },
    { devices: { ...account.devices, items: [{ ...device, unused: undefined }] } },
    { devices: { ...account.devices, items: [{ ...device, unseenSinceRestore: undefined }] } },
    { devices: { ...account.devices, items: [{ ...device, unseenSinceRestore: "yes" }] } },
    { devices: { ...account.devices, items: [{ ...device, inactive: undefined }] } },
    { mailboxRecovery: { retrying: 1 } },
    { mailboxRecovery: { retrying: false, reason: "not_a_reason" } }]) {
    expect(() => parseAppSnapshot({ ...value, account: { ...account, ...patch } })).toThrow();
  }
});

it("accepts all pairing phases and rejects missing phase payloads", () => {
  const pairings = [null, { session_id: "1", state: "waiting", pairing_code: "123", short_code: null, expires_at_ms: 0, replaced_previous_session: false },
    { session_id: "1", state: "comparing", words: ["merge", "live", "lumber", "hard"],
      approver_account_id: "a".repeat(64), approver_display_name: null, expires_at_ms: 1,
      confirmed: false },
    ...["connecting", "catching_up", "installing", "cancelling"].map((state) => ({ session_id: "1", state })),
    { session_id: "1", state: "recovery", reason: "interrupted", history_unavailable: true, bootstrap_pending: false },
    { session_id: "1", state: "discard_required", reason: "failed", discard_started: false },
    { session_id: "1", state: "failed", reason: "device_limit" }];
  for (const pairing of pairings) {
    const value = { ...snapshotFixture, account: { state: "uninitialized", pairing } };
    expect(parseAppSnapshot(value)).toEqual(value);
  }
  expect(() => parseAppSnapshot({ ...snapshotFixture,
    account: { state: "uninitialized", pairing: { session_id: "1", state: "waiting" } } })).toThrow();
});

it("accepts empty recovery identity and rejects partial identities", () => {
  const account = { state: "recovery_required", accountId: null, deviceId: null,
    deviceGeneration: null, backupPending: false };
  expect(parseAppSnapshot({ ...snapshotFixture, account }).account).toEqual(account);
  expect(() => parseAppSnapshot({ ...snapshotFixture,
    account: { ...account, deviceGeneration: 1 } })).toThrow();
});

it("accepts the native device_limit restore reason", () => {
  const account = { state: "recovery_required", accountId: "a".repeat(64),
    deviceId: "b".repeat(64), deviceGeneration: 1, backupPending: false,
    restoreStatus: { phase: "incomplete", reason: "device_limit", retrying: false,
      binding: { accountId: "a".repeat(64), localDeviceId: "b".repeat(64),
        localDeviceGeneration: 1, sessionId: "1", networkGeneration: "0", attemptGeneration: "1" } } };
  expect(parseAppSnapshot({ ...snapshotFixture, account }).account).toEqual(account);
});

it("rejects malformed conversation rows before returning a typed page", async () => {
  vi.mocked(invoke).mockResolvedValue({ revision: 1, messages: [{}], nextBeforeSeq: null,
    readThroughSeq: "0", readThroughCreatedAtMs: null });
  await expect(getConversationPage("a".repeat(64), null)).rejects.toMatchObject({ code: "bridge_validation_failed" });
});

it("accepts every native invalidation scope and full cause", () => {
  const id = "a".repeat(64);
  const scopes = [
    ...["account", "dmHistory", "activity", "spaceList", "messageClock", "mirror"].map((kind) => ({ kind })),
    { kind: "profilePhoto", accountId: id }, { kind: "conversation", peerAccountId: id },
    { kind: "delivery", peerAccountId: id, deliveryId: "a".repeat(32) },
    ...["space", "spacePresence", "spaceReports"].map((kind) => ({ kind, spaceId: id })),
    { kind: "spaceChannel", spaceId: id, channelId: id },
    { kind: "spaceMemberProfiles", spaceId: id, accountIds: null },
    { kind: "spaceMemberProfiles", spaceId: id, accountIds: [id] },
  ];
  for (const fullCause of [null, "overflow", "lag", "command"]) {
    const event = { revision: 0, accountId: id, sessionId: 1, full: fullCause !== null, fullCause, scopes };
    expect(parseInvalidation(event)).toEqual(event);
  }
});

it("keeps known scopes in a mixed invalidation batch and logs each dropped scope", () => {
  const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
  const event = { revision: 3, accountId: null, sessionId: 1, full: false, fullCause: null,
    scopes: [{ kind: "account" }, { kind: "futureScope", spaceId: "a".repeat(64) },
      { kind: "spaceChannel", spaceId: "a".repeat(64) }, { kind: "dmHistory" }] };
  expect(parseInvalidation(event).scopes).toEqual([{ kind: "account" }, { kind: "dmHistory" }]);
  expect(consoleError).toHaveBeenCalledTimes(2);
});

it.each(["pageCursor", "editedAtMs", "unreadable", "reactions"])(
  "requires native conversation field %s", async (field) => {
    const message: Record<string, unknown> = { direction: "incoming", peerAccountId: "a".repeat(64),
      deliveryId: "b".repeat(32), packetId: "c".repeat(64), createdAtMs: 0, admittedAtMs: 0,
      archiveSeq: "1", pageCursor: "1", text: "hello", editedAtMs: null, unreadable: false,
      replyTo: null, attachments: [], reactions: [] };
    delete message[field];
    vi.mocked(invoke).mockResolvedValue({ revision: 1, messages: [message], nextBeforeSeq: null,
      readThroughSeq: null, readThroughCreatedAtMs: null });
    await expect(getConversationPage("a".repeat(64), null)).rejects.toMatchObject({ code: "bridge_validation_failed" });
  },
);
