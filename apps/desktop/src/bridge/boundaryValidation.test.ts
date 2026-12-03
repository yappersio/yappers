import { friendFixture, snapshotFixture } from "./boundaryValidation.fixtures";
import { parseAppSnapshot } from "./snapshotDto";
import { parseContact } from "./contactDto";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { getAppSnapshot, getConversationPage } from "./backend";
import { blockContact, requestFriend } from "./contactsBridge";
import { listenForInvalidations, parseInvalidation } from "./stateEvents";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
beforeEach(() => { vi.resetAllMocks(); });
afterEach(() => { vi.restoreAllMocks(); });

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
    unused: false, inactive: false };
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
