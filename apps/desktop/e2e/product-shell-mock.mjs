import { hexId } from "./preview/ids.mjs";
import assert from "node:assert/strict";

// `installTauriMock` below is handed to Playwright's `addInitScript`, which
// serializes this one function's own source and runs it in the browser
// before any page script -- it must stay self-contained (only its own
// parameter, no closure over this module's other imports or exports).
export function installTauriMock(initial) {
  const mockId = (n) => n.toString(16).padStart(32, "0").repeat(2);
  window.__HUB_TEST_ONBOARDING_HANDOFF__ =
    initial.handoffMode ?? "skip";
  const nativeSetTimeout = window.setTimeout.bind(window);
  const nativeClearTimeout = window.clearTimeout.bind(window);
  const nativeSetInterval = window.setInterval.bind(window);
  const nativeClearInterval = window.clearInterval.bind(window);
  const activeTimeouts = new Set();
  const activeIntervals = new Set();

  // A baseline read latency (`initial.latencyMs`, default 0 -- only the
  // preview harness opts in) with small deterministic jitter, so timings
  // look realistic without making runs non-reproducible. A fixed-seed
  // mulberry32 generator, not Math.random(): the jitter sequence is the
  // same on every run.
  const latencyMs = initial.latencyMs ?? 0;
  let jitterState = 0x9e3779b9;
  function nextJitterMs() {
    jitterState = (jitterState + 0x6d2b79f5) | 0;
    let mixed = Math.imul(jitterState ^ (jitterState >>> 15), 1 | jitterState);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    const unit = ((mixed ^ (mixed >>> 14)) >>> 0) / 4_294_967_296;
    return Math.round((unit - 0.5) * latencyMs); // +/- half the base latency
  }
  function simulatedLatency() {
    if (latencyMs <= 0) return Promise.resolve();
    return new Promise((resolve) =>
      nativeSetTimeout(resolve, Math.max(0, latencyMs + nextJitterMs())),
    );
  }

  // A general per-command hold (`holdNext`/`releaseNext`, next to the
  // specific holds below and `failNext`): the next call to `command` waits
  // for `releaseNext(command)` before it answers, so loading, pending and
  // late-arrival states can be shot for any command, scoped ones included
  // (`space-portal-late-arrival` holds the destination's first
  // `scoped_channel_messages`).
  const pendingHolds = new Map();
  function awaitHold(command) {
    const hold = pendingHolds.get(command);
    if (hold === undefined) return Promise.resolve();
    pendingHolds.delete(command);
    return hold.promise;
  }
  window.setTimeout = (handler, delay, ...args) => {
    let timerId;
    const trackedHandler = (...handlerArgs) => {
      activeTimeouts.delete(timerId);
      if (typeof handler === "function") {
        handler(...handlerArgs);
      } else {
        Function(handler)();
      }
    };
    timerId = nativeSetTimeout(trackedHandler, delay, ...args);
    activeTimeouts.add(timerId);
    return timerId;
  };
  window.clearTimeout = (timerId) => {
    activeTimeouts.delete(timerId);
    nativeClearTimeout(timerId);
  };
  window.setInterval = (handler, delay, ...args) => {
    const timerId = nativeSetInterval(handler, delay, ...args);
    activeIntervals.add(timerId);
    return timerId;
  };
  window.clearInterval = (timerId) => {
    activeIntervals.delete(timerId);
    nativeClearInterval(timerId);
  };

  const listenerRecords = [];
  function trackListeners(target, targetName) {
    const nativeAdd = target.addEventListener.bind(target);
    const nativeRemove = target.removeEventListener.bind(target);
    target.addEventListener = (type, listener, options) => {
      const capture =
        typeof options === "boolean" ? options : Boolean(options?.capture);
      if (
        !listenerRecords.some(
          (record) =>
            record.targetName === targetName &&
            record.type === type &&
            record.listener === listener &&
            record.capture === capture,
        )
      ) {
        listenerRecords.push({
          targetName,
          type,
          listener,
          capture,
        });
      }
      nativeAdd(type, listener, options);
    };
    target.removeEventListener = (type, listener, options) => {
      const capture =
        typeof options === "boolean" ? options : Boolean(options?.capture);
      const index = listenerRecords.findIndex(
        (record) =>
          record.targetName === targetName &&
          record.type === type &&
          record.listener === listener &&
          record.capture === capture,
      );
      if (index >= 0) listenerRecords.splice(index, 1);
      nativeRemove(type, listener, options);
    };
  }
  trackListeners(window, "window");
  trackListeners(document, "document");

  const callbacks = {};
  let nextCallback = 1;
  let nextEvent = 1;
  const listeners = new Map();
  const listenerEvents = new Map();
  function unregisterListener(eventId) {
    const callbackId = listeners.get(eventId);
    if (callbackId !== undefined) delete callbacks[callbackId];
    listeners.delete(eventId);
    listenerEvents.delete(eventId);
  }
  let failCommand = null;
  let failCode = "mock_command_failed";
  let startupErrorCode = initial.initialStartupErrorCode ?? null;
  let holdStartupError = initial.holdStartupError ?? false;
  let startupRelease;
  const startupGate = initial.holdSnapshot
    ? new Promise((resolve) => {
        startupRelease = resolve;
      })
    : null;
  let nextSnapshotGate = null;
  let nextSnapshotRelease = null;
  let snapshotFetches = 0;
  let recentActivityCalls = 0;
  let activityPageCalls = 0;
  const activityPageCursors = [];
  let conversationPageCalls = 0;
  const conversationPageCursors = [];
  const conversationReadCalls = [];
  const conversationClearCalls = [];
  const sendPacketCalls = [];
  let nextConversationGate = null;
  let releaseNextConversation = null;
  let nextActivityGate = null;
  let releaseNextActivity = null;
  const deliveryActionCalls = [];
  let contentSettingsCalls = 0;
  const contentPolicyCalls = [];
  // Settings > Storage's last startup compaction and the request for the next start.
  const storageCompaction = structuredClone(initial.storageCompaction ?? {
    fileBytes: 734_003_200,
    requested: false,
    lastOutcome: "compacted",
    lastCompactedAtMs: Date.now() - 2 * 86_400_000,
  });
  let friendRequestCalls = 0;
  const relationshipCalls = [];
  const governanceCalls = [];
  let clipboardText = null;
  const startupOrder = [];
  let snapshot = structuredClone(initial.snapshot);
  let activity = structuredClone(initial.activity);
  // Fills the always-sent native facts a fixture row leaves out; explicit fixture facts win.
  function activityView(items) {
    return structuredClone(items).map((item) => {
      if (item.localDelivery && item.localDelivery.mailboxStored === undefined) item.localDelivery.mailboxStored = false;
      if (item.issue !== undefined) return item;
      const pending = item.direction === "outgoing" && ["pending", "retrying"].includes(item.state) && item.localDelivery !== null;
      const reason = item.state === "pending" ? "queued" : item.state === "retrying" ? "confirmation_pending"
        : item.state === "unavailable" ? "local_receipt_missing" : item.state === "expired" ? "expired"
        : item.state === "sent" || item.state === "failed" ? "local_delivery_missing" : "none";
      item.issue = { reason, source: "unknown", retryAvailable: pending && item.packetKind === "generic",
        cancelAvailable: pending, needsUserAction: false,
        recovery: ["local_receipt_missing", "local_delivery_missing"].includes(reason) ? "check_other_device"
          : reason === "expired" ? "open_conversation" : pending ? "wait" : "none" };
      return item;
    });
  }
  let providerActivity = structuredClone(initial.providerActivity ?? []);
  let activityPages = structuredClone(initial.activityPages ?? []);
  let conversationPages = structuredClone(initial.conversationPages ?? []);
  let settings = structuredClone(initial.settings);
  let storageWorld = {
    capturedAtMs: Date.now(),
    totalBytes: 3_355_443,
    partial: false,
    byScope: [
      { key: "dm:aiko", name: "Aiko", files: 2, bytes: 1_572_864 },
      { key: "space:tokyo", name: "Tokyo Crew · #general", files: 3, bytes: 1_782_579 },
      { key: "device", name: "This device", files: 3, bytes: 262_144 },
    ],
    byKind: [
      { kind: "attachments", files: 4, bytes: 2_097_152 },
      { kind: "stickers", files: 1, bytes: 262_144 },
      { kind: "avatars_covers", files: 1, bytes: 524_288 },
      { kind: "yapp_state", files: 2, bytes: 471_859 },
      { kind: "caches", files: 1, bytes: 0 },
    ],
    files: [
      { key: "dm:dm-aiko:delivery-one:content-one", scopeKey: "dm:aiko", kind: "attachments",
        chat: "Aiko", name: "trip-plan.fig", mediaType: "application/octet-stream",
        bytes: 1_048_576, dateMs: Date.now() - 2 * 86_400_000, ownUpload: false,
        lastKnownHolder: true, unshared: false, removable: true, canDelete: false, needsConfirmation: true },
      { key: "dm:dm-aiko:delivery-two:content-two", scopeKey: "dm:aiko", kind: "attachments",
        chat: "Aiko", name: "IMG_2041.HEIC", mediaType: "image/heic",
        bytes: 524_288, dateMs: Date.now() - 12 * 86_400_000, ownUpload: true,
        lastKnownHolder: true, unshared: false, removable: true, canDelete: false, needsConfirmation: true },
      { key: "space:room-tokyo:channel-general:message-one:origin-one:content-three",
        scopeKey: "space:tokyo", kind: "attachments", chat: "Tokyo Crew · #general",
        name: "Tokyo itinerary.pdf", mediaType: "application/pdf", bytes: 786_432,
        dateMs: Date.now() - 5 * 86_400_000, ownUpload: false, lastKnownHolder: false,
        unshared: false, removable: true, canDelete: true, needsConfirmation: false },
      { key: "space:room-tokyo:channel-general:message-two:origin-two:content-four",
        scopeKey: "space:tokyo", kind: "attachments", chat: "Tokyo Crew · #general",
        name: "night-market.jpg", mediaType: "image/jpeg", bytes: 996_147,
        dateMs: Date.now() - 40 * 86_400_000, ownUpload: false, lastKnownHolder: false,
        unshared: true, removable: true, canDelete: true, needsConfirmation: false },
      { key: "device:sticker", scopeKey: "device", kind: "stickers", chat: "This device",
        name: "wave.webp", mediaType: "image/webp", bytes: 262_144,
        dateMs: Date.now() - 70 * 86_400_000, ownUpload: true, lastKnownHolder: true,
        unshared: false, removable: false, canDelete: false, needsConfirmation: false },
      { key: "device:avatar", scopeKey: "device", kind: "avatars_covers", chat: "This device",
        name: "aiko.webp", mediaType: "image/webp", bytes: 524_288,
        dateMs: Date.now() - 20 * 86_400_000, ownUpload: true, lastKnownHolder: true,
        unshared: false, removable: false, canDelete: false, needsConfirmation: false },
      { key: "device:cache", scopeKey: "device", kind: "caches", chat: "This device",
        name: "pack.manifest", mediaType: "", bytes: 1_024,
        dateMs: Date.now() - 90 * 86_400_000, ownUpload: true, lastKnownHolder: true,
        unshared: false, removable: false, canDelete: false, needsConfirmation: false },
    ],
    yapps: [
      { instance: "11".repeat(16), name: "Checklist", iconHash: null, context: "dm", scopeKey: "dm:aiko",
        chat: "Aiko", bytes: 262_144, stateBytes: 196_608, webStorageBytes: 65_536, bundleBytes: 48_128,
        createdAtMs: Date.now() - 12 * 86_400_000, lastOpenedAtMs: Date.now() - 86_400_000, hosted: false },
      { instance: "22".repeat(16), name: "Packing list", iconHash: null, context: "channel",
        scopeKey: "space:tokyo", chat: "Tokyo Crew · #general", bytes: 209_715, stateBytes: 180_224,
        webStorageBytes: 29_491, bundleBytes: 61_440, createdAtMs: Date.now() - 20 * 86_400_000,
        lastOpenedAtMs: Date.now() - 4 * 86_400_000, hosted: false },
      { instance: "33".repeat(16), name: "Boncuk", iconHash: null, context: "channel",
        scopeKey: "space:tokyo", chat: "Tokyo Crew · #games", bytes: 1_310_720, stateBytes: 1_245_184,
        webStorageBytes: 65_536, bundleBytes: 102_400, createdAtMs: Date.now() - 60 * 86_400_000,
        lastOpenedAtMs: Date.now() - 45 * 86_400_000, hosted: true },
      { instance: "44".repeat(16), name: "XOX Arena", iconHash: null, context: "room",
        scopeKey: "space:tokyo", chat: "Tokyo Crew · #arcade", bytes: 0, stateBytes: 0,
        webStorageBytes: 0, bundleBytes: 30_720, createdAtMs: Date.now() - 9 * 86_400_000,
        lastOpenedAtMs: null, hosted: false },
    ],
    yappCleanup: { lastPassAtMs: Date.now() - 2 * 3_600_000, freedBytes: 3_407_872, cleaned: 3 },
    unsharedScopes: [],
  };
  const resourceBinding = () => ({ accountId: snapshot.account.accountId, localDeviceId: snapshot.account.deviceId,
    localDeviceGeneration: snapshot.account.deviceGeneration, sessionId: "1", networkGeneration: "1" });
  function checkResourceDraft(input) {
    const binding = resourceBinding();
    if (Object.keys(binding).some((key) => input.binding?.[key] !== binding[key]) || input.expectedRevision !== settings.policyRevision) {
      throw { code: "content_resource_policy_stale" };
    }
  }
  // The profile photos (test round 1, T9): the local account's, kept as raw bytes by
  // `update_profile`, and the others', which the world hands in as base64 by account id
  // (`initial.photos`); `profile_avatar` answers either as raw bytes, empty for none.
  const contactPhotos = initial.photos ?? {};
  let localPhoto = null;
  function photoBytes(base64) {
    const binary = atob(base64);
    return Uint8Array.from(binary, (character) => character.charCodeAt(0));
  }
  function photoKind(bytes) {
    const starts = (prefix, at = 0) => prefix.every((byte, index) => bytes[at + index] === byte);
    if (starts([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) return "image/png";
    if (starts([0x52, 0x49, 0x46, 0x46]) && starts([0x57, 0x45, 0x42, 0x50], 8)) return "image/webp";
    if (starts([0xff, 0xd8, 0xff])) return "image/jpeg";
    return null;
  }
  /** What `update_profile`'s `avatar` argument asks for, refused as the backend refuses a photo that is no small avatar. */
  function photoChange(avatar) {
    if (avatar === null || avatar === undefined) return { kind: "keep" };
    if (avatar.kind === "remove") return { kind: "remove" };
    let bytes;
    try {
      bytes = photoBytes(avatar.avatarBase64);
    } catch {
      throw { code: "profile_avatar_malformed" };
    }
    if (bytes.length === 0) throw { code: "profile_avatar_empty" };
    if (bytes.length > 55138) throw { code: "profile_avatar_too_large" };
    if (photoKind(bytes) === null) throw { code: "profile_avatar_unsupported_type" };
    return { kind: "set", bytes };
  }
  /** C25: what `update_profile`'s `banner` argument does, refused as the backend refuses a key of the wrong shape. */
  function bannerChange(banner, current) {
    if (banner === null || banner === undefined) return current;
    if (banner.kind === "remove") return null;
    if (typeof banner.key !== "string" || !/^[a-z0-9-]{1,40}$/u.test(banner.key)) {
      throw { code: "profile_banner_invalid" };
    }
    return banner.key;
  }
  let nextFriendOutcome = null;
  let nextRevokeOutcome = null;
  let nextDeliveryActionOutcome = null;
  let nextPacketOutcome = null;
  let nextFriendRequestGate = null;
  let releaseNextFriendRequest = null;
  let nextRelationshipGate = null;
  let releaseNextRelationship = null;
  let nextRelationshipFailure = null;
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: {
      async readText() {
        return clipboardText ?? "";
      },
      async writeText(value) {
        clipboardText = value;
      },
    },
  });
  const backupWords =
    "sample-01 sample-02 sample-03 sample-04 sample-05 sample-06 sample-07 sample-08 sample-09 sample-10 sample-11 sample-12";
  const verificationPositions = [1, 5, 9];
  const createdAccount = {
    state: "ready",
    accountId: "a".repeat(64),
    deviceId: "d".repeat(64),
    deviceGeneration: 1,
    profile: null,
    friendInvite: null,
    contacts: [],
    devices: {
      manifestId: mockId(1),
      items: [
        {
          deviceId: "d".repeat(64),
          deviceGeneration: 1,
          status: "active",
          isLocal: true,
          name: null, platform: null, addedAtMs: null, lastActiveAtMs: null,
          unused: false, unseenSinceRestore: false, inactive: false,
          irohEndpointId: "e".repeat(64),
        },
      ],
    },
    isAdmin: true,
    backupPending: true,
  };
  const importedAccount = {
    ...structuredClone(createdAccount),
    profile: {
      displayName: "Imported identity",
      about: "Recovered profile",
      status: null,
      hasAvatar: false,
      photoHash: null,
      banner: null,
      automated: false,
      revision: 4,
    },
    backupPending: false,
  };
  function emitEvent(event, payload) {
    for (const [eventId, callbackId] of listeners) {
      if (listenerEvents.get(eventId) !== event) continue;
      callbacks[callbackId]?.({
        event,
        id: eventId,
        payload: structuredClone(payload),
      });
    }
  }
  /** T49 preview: tells the page the approver comparison snapshot changed. */
  function emitSnapshotChanged() {
    const accountId =
      snapshot.account.state === "ready" ||
      snapshot.account.state === "recovery_required"
        ? snapshot.account.accountId
        : null;
    for (const [eventId, callbackId] of listeners) {
      if (listenerEvents.get(eventId) !== "app-state-changed") continue;
      callbacks[callbackId]?.({
        event: "app-state-changed",
        id: eventId,
        payload: {
          revision: snapshot.revision,
          accountId,
          sessionId: 1,
          full: true,
          fullCause: "command",
          scopes: [],
        },
      });
    }
  }
  /** The fixture's right four words; only the mock host knows them in a picker. */
  const PREVIEW_WORDS = ["merge", "live", "lumber", "hard"];
  /**
   * The approver's waiting or confirmed comparison: the four words to read for a scanned code,
   * or seven shuffled candidates to pick from for a code this device showed (`picker`).
   */
  function previewComparison(confirmed, picker = false) {
    return {
      sessionId: "51".repeat(16),
      words: picker ? null : [...PREVIEW_WORDS],
      candidates: picker ? ["hard", "across", "live", "acoustic", "merge", "action", "lumber"] : null,
      accountId: snapshot.account.accountId,
      displayName: snapshot.account.profile?.displayName ?? null,
      expiresAtMs: Date.now() + 120_000,
      confirmed,
    };
  }
  function previewInvitation(state) {
    return {
      sessionId: "52".repeat(16),
      state,
      // A real `hubjoin:` code is about 240 z-base-32 characters.
      pairingCode: state === "shown" ? `hubjoin:${"ybndrfg8ejkmcpqxot1uwisza345h769".repeat(8).slice(0, 240)}` : null,
      shortCode: state === "shown" ? "7KQ2M-XD4PB" : null,
      expiresAtMs: Date.now() + 300_000,
      errorCode: null,
    };
  }
  function readyAccount() {
    return snapshot.account.state === "ready" ? snapshot.account : null;
  }
  // A caller in the page itself (the dev-only preview) may hand in a backend
  // for every command this mock does not know; a harness passing serialized
  // state through `addInitScript` cannot, and keeps the unknown-command error.
  const fallback =
    initial.createFallback?.({
      emit: emitEvent,
      revision: () => snapshot.revision,
      accountId: () => readyAccount()?.accountId ?? null,
      deviceId: () => readyAccount()?.deviceId ?? null,
    }) ?? null;
  window.__TAURI_INTERNALS__ = {
    callbacks,
    transformCallback(callback, once = false) {
      const id = nextCallback++;
      callbacks[id] = (payload) => {
        callback?.(payload);
        if (once) delete callbacks[id];
      };
      return id;
    },
    unregisterCallback(id) {
      delete callbacks[id];
    },
    async invoke(command, args = {}) {
      await simulatedLatency();
      await awaitHold(command);
      if (failCommand === command) {
        failCommand = null;
        const code = failCode;
        failCode = "mock_command_failed";
        if (command === "get_recent_activity") recentActivityCalls += 1;
        if (command === "get_activity_page") activityPageCalls += 1;
        if (command === "get_conversation_page") conversationPageCalls += 1;
        if (command === "get_content_resource_settings") contentSettingsCalls += 1;
        if (command === "update_content_resource_settings") {
          contentPolicyCalls.push(structuredClone(args.settings));
        }
        throw { code };
      }
      switch (command) {
        case "plugin:event|listen": {
          if (!startupOrder.includes("listen")) startupOrder.push("listen");
          const eventId = nextEvent++;
          listeners.set(eventId, args.handler);
          listenerEvents.set(eventId, args.event);
          return eventId;
        }
        case "plugin:event|unlisten":
          unregisterListener(args.eventId);
          return null;
        // A page-side emit stands in for the backend's own event (a preview drives a
        // notification click this way: `notification-clicked` with its target text).
        case "plugin:event|emit":
          emitEvent(args.event, args.payload);
          return null;
        case "app_password_status":
          // Test round 1, T30: a device without an app password, so nothing is locked and the
          // shell mounts as it always did (the UI shows nothing until it knows the lock).
          return { passwordSet: false, locked: false, keysSealed: false, retryAtMs: null, seq: 0 };
        case "get_app_snapshot": {
          if (!startupOrder.includes("get_app_snapshot")) startupOrder.push("get_app_snapshot");
          snapshotFetches += 1;
          if (startupErrorCode !== null) {
            const code = startupErrorCode;
            if (!holdStartupError) startupErrorCode = null;
            throw { code };
          }
          if (startupGate !== null) await startupGate;
          if (nextSnapshotGate !== null) {
            await nextSnapshotGate;
            nextSnapshotGate = null;
            nextSnapshotRelease = null;
          }
          return structuredClone(snapshot);
        }
        // Labelled preview transport observations; no real endpoint/path claim.
        case "get_connected_peers": {
          if (snapshot.account.state !== "ready") throw { code: "friend_network_unavailable" };
          const fixture = initial.connectedPeers ?? {
            available: snapshot.backend.network?.state === "ready", partial: false,
            homeRelayHost: "eu-1.relay.yappers.io", privateMode: false,
            peers: [
              { endpointId: "10".repeat(32), accountId: "b".repeat(64), deviceId: "e".repeat(64),
                deviceGeneration: 1, isSibling: false, kind: "person", mirrorSpaceName: null,
                displayName: "Ada", paths: ["direct"], relayHosts: [], directPaths: ["direct_lan"],
                connectedSinceMs: Date.now() - 84_000, purpose: "friend",
                purposeAccountId: "b".repeat(64), purposeDeviceId: null,
                purposeDeviceGeneration: null, purposeSpaceId: null, purposeSpaceName: null,
                purposeDisplayName: null, connectionCount: 1, rttMs: 24 },
              { endpointId: "20".repeat(32), accountId: snapshot.account.accountId,
                deviceId: "f".repeat(64), deviceGeneration: 2, isSibling: true, kind: "own_device",
                mirrorSpaceName: null, displayName: null, paths: ["relayed"],
                relayHosts: ["eu-1.relay.yappers.io"], directPaths: [], connectedSinceMs: Date.now() - 600_000,
                purpose: "space_member", purposeAccountId: snapshot.account.accountId,
                purposeDeviceId: "f".repeat(64), purposeDeviceGeneration: 2,
                purposeSpaceId: "9".repeat(64), purposeSpaceName: "Tokyo Crew",
                purposeDisplayName: "Another device", connectionCount: 1, rttMs: 38 },
              { endpointId: "30".repeat(32), accountId: null, deviceId: null, deviceGeneration: null,
                isSibling: false, kind: "mailbox", mirrorSpaceName: null, displayName: null,
                paths: ["relayed"], relayHosts: ["eu-1.relay.yappers.io"], directPaths: [],
                connectedSinceMs: Date.now() - 12_000, purpose: "mailbox",
                purposeAccountId: null, purposeDeviceId: null, purposeDeviceGeneration: null,
                purposeSpaceId: null, purposeSpaceName: null, purposeDisplayName: null,
                connectionCount: 1, rttMs: 52 },
              { endpointId: "40".repeat(32), accountId: null, deviceId: null, deviceGeneration: null,
                isSibling: false, kind: "mirror", mirrorSpaceName: "Tokyo Crew", displayName: null,
                paths: ["direct"], relayHosts: [], directPaths: ["direct_internet"],
                connectedSinceMs: Date.now() - 300_000, purpose: "mirror",
                purposeAccountId: null, purposeDeviceId: null, purposeDeviceGeneration: null,
                purposeSpaceId: "9".repeat(64), purposeSpaceName: "Tokyo Crew",
                purposeDisplayName: null, connectionCount: 1, rttMs: 41 },
              { endpointId: "50".repeat(32), accountId: null, deviceId: null, deviceGeneration: null,
                isSibling: false, kind: "unknown", mirrorSpaceName: null, displayName: null,
                paths: ["unknown"], relayHosts: [], directPaths: [], connectedSinceMs: null,
                purpose: "unknown", purposeAccountId: null, purposeDeviceId: null,
                purposeDeviceGeneration: null, purposeSpaceId: null, purposeSpaceName: null,
                purposeDisplayName: null, connectionCount: 1, rttMs: null },
            ],
          };
          return { accountId: snapshot.account.accountId, localDeviceId: snapshot.account.deviceId,
            localDeviceGeneration: snapshot.account.deviceGeneration, capturedAtMs: Date.now(),
            available: fixture.available, partial: fixture.partial, settling: fixture.settling ?? false,
            homeRelayHost: fixture.homeRelayHost ?? "eu-1.relay.yappers.io",
            privateMode: fixture.privateMode ?? false,
            peers: fixture.available ? structuredClone(fixture.peers) : [],
            deviceConnections: structuredClone(fixture.deviceConnections ?? []) };
        }
        case "create_account":
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: structuredClone(createdAccount),
          };
          return {
            snapshot: structuredClone(snapshot),
            verificationPositions: [...verificationPositions],
            backupWords,
          };
        case "resume_account_backup":
          return {
            snapshot: structuredClone(snapshot),
            verificationPositions: [...verificationPositions],
            backupWords,
          };
        case "confirm_account_backup": {
          const expected = verificationPositions.map(
            (position) => backupWords.split(" ")[position],
          );
          if (
            !Array.isArray(args.verificationWords) ||
            args.verificationWords.length !== expected.length ||
            args.verificationWords.some(
              (word, index) => word !== expected[index],
            )
          ) {
            throw { code: "backup_verification_failed" };
          }
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              backupPending: false,
            },
          };
          return structuredClone(snapshot);
        }
        case "import_account": {
          const wordCount = args.words.trim().split(/\s+/).length;
          if (wordCount !== 12 && wordCount !== 24) {
            throw { code: "invalid_seed_phrase" };
          }
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: structuredClone(importedAccount),
          };
          return structuredClone(snapshot);
        }
        case "enable_device_admin":
          governanceCalls.push({
            command,
            wordsPresent: typeof args.words === "string" && args.words.length > 0,
          });
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: { ...snapshot.account, isAdmin: true },
          };
          return structuredClone(snapshot);
        case "show_pairing_code": {
          const state = initial.pairingInvitation ?? "shown";
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              pairingInvitation: previewInvitation(state),
              pairingApproval:
                state === "connecting" && initial.pairingApproval !== undefined
                  ? previewComparison(initial.pairingApproval === "confirmed", true)
                  : null,
            },
          };
          emitSnapshotChanged();
          return structuredClone(snapshot);
        }
        case "cancel_pairing_code": {
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: { ...snapshot.account, pairingInvitation: null, pairingApproval: null },
          };
          emitSnapshotChanged();
          return structuredClone(snapshot);
        }
        case "approve_pairing": {
          governanceCalls.push({
            command,
            pairingCodePresent:
              typeof args.pairingCode === "string" &&
              args.pairingCode.length > 0,
          });
          // T49 preview: hold the approval on the approver's comparison words until the
          // scenario has been captured.
          if (initial.pairingApproval !== undefined) {
            snapshot = {
              ...snapshot,
              revision: snapshot.revision + 1,
              account: {
                ...snapshot.account,
                pairingApproval: previewComparison(initial.pairingApproval === "confirmed"),
              },
            };
            emitSnapshotChanged();
            await new Promise(() => {});
          }
          const pairedDeviceId = "7".repeat(64);
          const pairedDeviceGeneration = 7;
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              devices: {
                ...snapshot.account.devices,
                items: [
                  ...snapshot.account.devices.items,
                  {
                    deviceId: pairedDeviceId,
                    deviceGeneration: pairedDeviceGeneration,
                    status: "active",
                    isLocal: false,
                    name: null, platform: null, addedAtMs: null, lastActiveAtMs: null,
                    unused: false, unseenSinceRestore: false, inactive: false,
                    irohEndpointId: null,
                  },
                ],
              },
            },
          };
          return {
            snapshot: structuredClone(snapshot),
            pairedDeviceId,
            pairedDeviceGeneration,
          };
        }
        case "answer_pairing_words": {
          const approval = snapshot.account.pairingApproval;
          if (approval === undefined || approval === null) {
            throw { code: "pairing_not_active" };
          }
          // As the host: a picker's Match counts only with the right four words.
          const picked = Array.isArray(args.pickedWords) ? [...args.pickedWords].sort() : null;
          const matches = args.matches === true && (approval.candidates === null
            || (picked !== null && picked.join("\u0000") === [...PREVIEW_WORDS].sort().join("\u0000")));
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              pairingApproval: matches ? { ...approval, confirmed: true } : null,
              pairingInvitation: matches || snapshot.account.pairingInvitation == null
                ? snapshot.account.pairingInvitation
                : { ...snapshot.account.pairingInvitation, state: "failed", pairingCode: null,
                  errorCode: "pairing_words_mismatch" },
            },
          };
          emitSnapshotChanged();
          return structuredClone(snapshot);
        }
        case "cancel_pairing_approval": {
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: { ...snapshot.account, pairingApproval: null },
          };
          emitSnapshotChanged();
          return structuredClone(snapshot);
        }
        case "revoke_device": {
          governanceCalls.push({
            command,
            deviceId: args.deviceId,
            deviceGeneration: args.deviceGeneration,
          });
          const target = snapshot.account.devices.items.find(
            (device) =>
              device.deviceId === args.deviceId &&
              device.deviceGeneration === args.deviceGeneration,
          );
          if (target === undefined || target.isLocal) {
            throw {
              code:
                target?.isLocal === true
                  ? "cannot_revoke_local_device"
                  : "device_generation_not_active",
            };
          }
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              devices: {
                ...snapshot.account.devices,
                manifestId: mockId(0x1000 + snapshot.revision),
                items: snapshot.account.devices.items.map((device) =>
                  device.deviceId === args.deviceId &&
                  device.deviceGeneration === args.deviceGeneration
                    ? { ...device, status: "revoked" }
                    : device,
                ),
              },
            },
          };
          const outcome = nextRevokeOutcome ?? {};
          nextRevokeOutcome = null;
          return {
            revision: snapshot.revision,
            snapshot:
              outcome.snapshotNull === true
                ? null
                : structuredClone(snapshot),
            deviceId: args.deviceId,
            deviceGeneration: args.deviceGeneration,
            manifestId: snapshot.account.devices.manifestId,
            frozenSeq: 42,
            viewRefreshDegraded: outcome.viewRefreshDegraded ?? false,
            networkRefreshFailed: outcome.networkRefreshFailed ?? false,
            snapshotRefreshFailed: outcome.snapshotRefreshFailed ?? false,
          };
        }
        case "get_message_deliveries":
          return activityView(activity).filter((item) =>
            item.peerAccountId === args.peerAccountId && args.deliveryIds.includes(item.deliveryId));
        case "get_recent_activity": {
          recentActivityCalls += 1;
          const response = {
            revision: snapshot.revision,
            items: activityView(activity),
            providerItems: structuredClone(providerActivity),
          };
          if (nextActivityGate !== null) {
            await nextActivityGate;
            nextActivityGate = null;
            releaseNextActivity = null;
          }
          return response;
        }
        case "get_activity_page":
          activityPageCalls += 1;
          activityPageCursors.push(structuredClone(args.after ?? null));
          {
            const configured = activityPages.find(
              (entry) =>
                JSON.stringify(entry.after) ===
                JSON.stringify(args.after ?? null),
            );
            if (configured !== undefined) {
              return { ...structuredClone(configured.response), items: activityView(configured.response.items) };
            }
          }
          return {
            revision: snapshot.revision,
            items: activityView(activity),
            nextCursor: null,
          };
        case "get_conversation_page": {
          conversationPageCalls += 1;
          conversationPageCursors.push(args.beforeSeq ?? null);
          if (nextConversationGate !== null) {
            await nextConversationGate;
            nextConversationGate = null;
            releaseNextConversation = null;
          }
          const configured = conversationPages.find(
            (entry) => entry.beforeSeq === (args.beforeSeq ?? null),
          );
          if (configured !== undefined) {
            return {
              ...structuredClone(configured.response),
              revision: snapshot.revision,
            };
          }
          return {
            revision: snapshot.revision,
            messages: [],
            nextBeforeSeq: null,
            readThroughSeq: null,
            readThroughCreatedAtMs: null,
          };
        }
        case "get_dm_summary_pages": {
          const configured = conversationPages.find((entry) => entry.beforeSeq === null);
          return args.peerAccountIds.map((peerAccountId) => ({
            peerAccountId,
            page: configured === undefined
              ? { revision: snapshot.revision, messages: [], nextBeforeSeq: null, readThroughSeq: null, readThroughCreatedAtMs: null }
              : { ...structuredClone(configured.response), revision: snapshot.revision },
            errorCode: null,
          }));
        }
        case "mark_conversation_read":
          conversationReadCalls.push({
            peerAccountId: args.peerAccountId,
            archiveSeq: args.archiveSeq,
          });
          return {
            revision: snapshot.revision,
            readThroughSeq: args.archiveSeq,
          };
        case "clear_conversation_history": {
          conversationClearCalls.push({
            peerAccountId: args.peerAccountId,
          });
          let removed = 0;
          for (const page of conversationPages) {
            removed += page.response.messages.length;
            page.response.messages = [];
            page.response.nextBeforeSeq = null;
            page.response.readThroughSeq = null;
          }
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
          };
          return {
            revision: snapshot.revision,
            removed,
          };
        }
        case "send_packet": {
          sendPacketCalls.push({
            peerAccountId: args.peerAccountId,
            contentType: args.contentType,
            payload: [...args.payload],
          });
          const outcome = nextPacketOutcome ?? {};
          nextPacketOutcome = null;
          if (outcome.historyMessage !== undefined) {
            const newest = conversationPages.find(
              (entry) => entry.beforeSeq === null,
            );
            newest?.response.messages.unshift(
              structuredClone(outcome.historyMessage),
            );
          }
          return {
            revision: snapshot.revision,
            snapshot: null,
            // The composer only adopts a response bound to the account and
            // peer it sent for (`ownsMessageSendResponse`), as the real
            // command's response is.
            accountId: snapshot.account.accountId,
            peerAccountId: args.peerAccountId,
            deliveryId: outcome.deliveryId ?? mockId(0x600 + sendPacketCalls.length).slice(0, 32),
            packetId: outcome.packetId ?? mockId(0x700 + sendPacketCalls.length),
            deliveryPath: outcome.deliveryPath ?? "deferred",
            receiptVerified: outcome.receiptVerified ?? false,
            outboxPending: outcome.outboxPending ?? true,
            deliveryStateDegraded:
              outcome.deliveryStateDegraded ?? false,
            snapshotRefreshFailed:
              outcome.snapshotRefreshFailed ?? false,
          };
        }
        case "retry_delivery":
        case "cancel_delivery": {
          deliveryActionCalls.push({
            command,
            peerAccountId: args.peerAccountId,
            deliveryId: args.deliveryId,
          });
          const outcome = nextDeliveryActionOutcome ?? {};
          nextDeliveryActionOutcome = null;
          const attempted = outcome.attempted ?? 1;
          const delivered = outcome.delivered ?? 0;
          const clock = Date.now();
          if (command === "cancel_delivery") {
            const target = activity.find((item) => item.deliveryId === args.deliveryId && item.peerAccountId === args.peerAccountId);
            if (target) {
              target.state = "failed";
              target.issue = { reason: "cancelled", source: "local_state", retryAvailable: false,
                cancelAvailable: false, needsUserAction: false, recovery: "none" };
              if (target.localDelivery) { target.localDelivery.terminalAtMs = clock; target.localDelivery.nextRetryAtMs = null; }
            }
          }
          return {
            revision: snapshot.revision,
            attempted,
            delivered,
            deferred: outcome.deferred ?? (command === "retry_delivery" ? 1 : 0),
            state:
              outcome.state ??
              (command === "cancel_delivery" ? "cancelled" : null),
            retry: command === "cancel_delivery" ? null : outcome.retry ?? {
              outcome: delivered > 0 ? "delivered" : attempted > 0 ? "still_waiting" : "not_attempted",
              attemptedAtMs: attempted > 0 ? clock : null, completedAtMs: clock,
              reason: delivered > 0 ? "none" : "confirmation_pending", failureStage: null, failureCode: null,
            },
          };
        }
        case "get_content_resource_settings":
          contentSettingsCalls += 1;
          return { ...structuredClone(settings), binding: resourceBinding() };
        case "storage_snapshot":
          return structuredClone(storageWorld);
        case "storage_delete": {
          const keys = new Set((args.input?.items ?? []).map((item) => item.key));
          const removed = storageWorld.files.filter((file) => keys.has(file.key));
          storageWorld.files = storageWorld.files.filter((file) => !keys.has(file.key));
          storageWorld.totalBytes -= removed.reduce((sum, file) => sum + file.bytes, 0);
          return { removed: removed.length, failed: 0 };
        }
        case "storage_yapp_delete": {
          const input = args.input ?? {};
          const ids = new Set(input.all ? storageWorld.yapps.map((yapp) => yapp.instance) : input.instances ?? []);
          let freedBytes = 0;
          let cleared = 0;
          storageWorld.yapps = storageWorld.yapps.flatMap((yapp) => {
            if (!ids.has(yapp.instance)) return [yapp];
            cleared += 1;
            // A hosted Yapp, a DM's and an app room's keep their state; the rest rebuilds it.
            const state = yapp.hosted || yapp.context !== "channel" ? yapp.stateBytes : 0;
            freedBytes += yapp.bytes - state;
            if (state === 0) return [];
            return [{ ...yapp, bytes: state, webStorageBytes: 0 }];
          });
          storageWorld.totalBytes -= freedBytes;
          return { cleared, failed: 0, freedBytes };
        }
        case "storage_unshare": {
          const input = args.input ?? {};
          if (input.kind === "chat") {
            storageWorld.unsharedScopes = input.unshared
              ? [...new Set([...storageWorld.unsharedScopes, input.key])]
              : storageWorld.unsharedScopes.filter((key) => key !== input.key);
          } else {
            const file = storageWorld.files.find((entry) => entry.key === input.key);
            if (file) file.unshared = Boolean(input.unshared);
          }
          return null;
        }
        case "storage_prune": {
          const cutoff = Date.now() - (args.input?.olderThanAgeMs ?? 0);
          const removable = storageWorld.files.filter((file) =>
            file.canDelete && file.dateMs <= cutoff &&
            (!args.input?.scopeKey || file.scopeKey === args.input.scopeKey));
          const keys = new Set(removable.map((file) => file.key));
          storageWorld.files = storageWorld.files.filter((file) => !keys.has(file.key));
          storageWorld.totalBytes -= removable.reduce((sum, file) => sum + file.bytes, 0);
          return { removed: removable.length, failed: 0,
            freedBytes: removable.reduce((sum, file) => sum + file.bytes, 0) };
        }
        case "storage_compaction_status":
          return structuredClone(storageCompaction);
        case "request_storage_compaction":
          storageCompaction.requested = true;
          return null;
        case "current_device_revocation":
          return { accountId: snapshot.account.accountId, localDeviceId: snapshot.account.deviceId,
            localDeviceGeneration: snapshot.account.deviceGeneration, sessionId: "1", networkGeneration: "1",
            revoked: false, reason: null };
        case "preview_content_resource_settings": {
          checkResourceDraft(args.settings);
          const releaseCount = Math.max(0, settings.contentCount - args.settings.maxContentCount);
          const releaseBytes = releaseCount === 0 ? 0 : Math.round(settings.ciphertextBytes * releaseCount / Math.max(1, settings.contentCount));
          return { binding: structuredClone(args.settings.binding), policyRevision: settings.policyRevision, capturedAtMs: Date.now(),
            releaseCount, releaseBytes, remainingCount: settings.contentCount - releaseCount,
            remainingBytes: settings.ciphertextBytes - releaseBytes };
        }
        case "update_content_resource_settings": {
          checkResourceDraft(args.settings);
          contentPolicyCalls.push(structuredClone(args.settings));
          settings = {
            ...settings,
            binding: structuredClone(args.settings.binding),
            enabled: args.settings.enabled,
            paused: args.settings.paused,
            maxDiskBytes: args.settings.maxDiskBytes,
            maxContentCount: args.settings.maxContentCount,
            maxServeConcurrency: args.settings.maxServeConcurrency,
            maxUploadBytesPerSecond: args.settings.maxUploadBytesPerSecond,
            networkCondition: args.settings.networkCondition,
            batteryCondition: args.settings.batteryCondition,
            revision: settings.revision + 1,
            policyRevision: settings.policyRevision + 1,
          };
          return structuredClone(settings);
        }
        case "update_profile": {
          const change = photoChange(args.avatar);
          const banner = bannerChange(args.banner, snapshot.account.profile?.banner ?? null);
          if (change.kind === "set") localPhoto = change.bytes;
          if (change.kind === "remove") localPhoto = null;
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              profile: {
                displayName: args.displayName,
                about: args.about || null,
                status: args.status || null,
                hasAvatar:
                  change.kind === "keep" ? (snapshot.account.profile?.hasAvatar ?? false) : change.kind === "set",
                photoHash: null,
                banner,
                automated: snapshot.account.profile?.automated ?? false,
                revision: (snapshot.account.profile?.revision ?? 0) + 1,
              },
            },
          };
          return structuredClone(snapshot);
        }
        case "profile_avatar": {
          if (typeof args.accountId !== "string" || !/^[0-9a-f]{64}$/u.test(args.accountId)) {
            throw { code: "invalid_account_id" };
          }
          const stored =
            readyAccount()?.accountId === args.accountId
              ? localPhoto
              : contactPhotos[args.accountId] === undefined
                ? null
                : photoBytes(contactPhotos[args.accountId].base64);
          return stored === null ? new ArrayBuffer(0) : stored.slice().buffer;
        }
        case "prepare_friend_invite":
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              friendInvite: "hub1-published-friend-code",
            },
          };
          return structuredClone(snapshot);
        case "request_friend":
        // A code's request answers as the invite's does, after the moment a real one takes.
        case "request_friend_by_code": {
          friendRequestCalls += 1;
          if (command === "request_friend_by_code") await new Promise((resolve) => setTimeout(resolve, 1_500));
          const outcome = nextFriendOutcome ?? {
            deliveryPath: "direct_receipt",
            receiptVerified: true,
            outboxPending: false,
            localFriendInvitePrepared: true,
            deliveryStateDegraded: false,
            networkRefreshFailed: false,
          };
          nextFriendOutcome = null;
          const gate = nextFriendRequestGate;
          nextFriendRequestGate = null;
          if (gate !== null) await gate;
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
          };
          return {
            snapshot: structuredClone(snapshot),
            requestId: mockId(0x100 + friendRequestCalls).slice(0, 32),
            deliveryId: mockId(0x200 + friendRequestCalls).slice(0, 32),
            packetId: mockId(0x300 + friendRequestCalls),
            ...outcome,
          };
        }
        case "accept_contact": {
          relationshipCalls.push(command);
          const gate = nextRelationshipGate;
          nextRelationshipGate = null;
          if (gate !== null) await gate;
          const contact = snapshot.account.contacts.find(
            (candidate) => candidate.requestId === args.requestId,
          );
          if (contact === undefined) {
            throw { code: "friend_decision_failed" };
          }
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              contacts: snapshot.account.contacts.map((candidate) =>
                candidate.accountId === contact.accountId
                  ? {
                      ...candidate,
                      state: "accepted",
                      requestId: null,
                      canAccept: false,
                      canIgnore: false,
                      canBlock: true,
                    }
                  : candidate,
              ),
            },
          };
          return {
            snapshot: structuredClone(snapshot),
            requestId: args.requestId,
            deliveryId: mockId(0x400 + relationshipCalls.length).slice(0, 32),
            packetId: mockId(0x500 + relationshipCalls.length),
            deliveryPath: "direct_receipt",
            receiptVerified: true,
            outboxPending: false,
            localFriendInvitePrepared: true,
            deliveryStateDegraded: false,
            networkRefreshFailed: false,
          };
        }
        case "ignore_contact": {
          relationshipCalls.push(command);
          const contact = snapshot.account.contacts.find(
            (candidate) =>
              candidate.accountId === args.peerAccountId &&
              candidate.requestId === args.requestId,
          );
          if (contact === undefined) {
            throw { code: "friend_decision_failed" };
          }
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              contacts: snapshot.account.contacts.map((candidate) =>
                candidate.accountId === contact.accountId
                  ? {
                      ...candidate,
                      state: "ignored",
                      requestId: null,
                      canAccept: false,
                      canIgnore: false,
                      canBlock: true,
                    }
                  : candidate,
              ),
            },
          };
          return structuredClone(snapshot);
        }
        case "block_contact": {
          relationshipCalls.push(command);
          const gate = nextRelationshipGate;
          nextRelationshipGate = null;
          if (gate !== null) await gate;
          const failure = nextRelationshipFailure;
          nextRelationshipFailure = null;
          if (failure !== null) throw { code: failure };
          const contact = snapshot.account.contacts.find(
            (candidate) => candidate.accountId === args.peerAccountId,
          );
          if (contact === undefined) {
            throw { code: "friend_decision_failed" };
          }
          snapshot = {
            ...snapshot,
            revision: snapshot.revision + 1,
            account: {
              ...snapshot.account,
              contacts: snapshot.account.contacts.map((candidate) =>
                candidate.accountId === contact.accountId
                  ? {
                      ...candidate,
                      state: "blocked",
                      requestId: null,
                      canAccept: false,
                      canIgnore: false,
                      canBlock: false,
                    }
                  : candidate,
              ),
            },
          };
          return structuredClone(snapshot);
        }
        default:
          if (fallback !== null) return fallback(command, args);
          throw { code: `unexpected_mock_command:${command}` };
      }
    },
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener(_event, eventId) {
      unregisterListener(eventId);
    },
  };
  window.__HUB_TEST__ = {
    startupOrder: () => startupOrder.slice(),
    clipboardText: () => clipboardText,
    resetClipboardText: () => {
      clipboardText = null;
    },
    friendRequestCalls: () => friendRequestCalls,
    relationshipCalls: () => relationshipCalls.slice(),
    governanceCalls: () => governanceCalls.slice(),
    allowStartup() {
      holdStartupError = false;
      startupErrorCode = null;
    },
    snapshotFetches: () => snapshotFetches,
    recentActivityCalls: () => recentActivityCalls,
    activityPageCalls: () => activityPageCalls,
    activityPageCursors: () => structuredClone(activityPageCursors),
    conversationPageCalls: () => conversationPageCalls,
    conversationPageCursors: () => conversationPageCursors.slice(),
    conversationReadCalls: () => structuredClone(conversationReadCalls),
    conversationClearCalls: () => structuredClone(conversationClearCalls),
    conversationMessageCount: () =>
      conversationPages.reduce(
        (count, page) => count + page.response.messages.length,
        0,
      ),
    sendPacketCalls: () => structuredClone(sendPacketCalls),
    deliveryActionCalls: () => structuredClone(deliveryActionCalls),
    contentSettingsCalls: () => contentSettingsCalls,
    contentPolicyCalls: () => structuredClone(contentPolicyCalls),
    storageCompaction: () => structuredClone(storageCompaction),
    listenerEventNames: () => [...listenerEvents.values()],
    resources: () => ({
      callbacks: Object.keys(callbacks).length,
      nativeEventListeners: listeners.size,
      timeouts: activeTimeouts.size,
      intervals: activeIntervals.size,
      windowKeydown: listenerRecords.filter(
        (record) =>
          record.targetName === "window" && record.type === "keydown",
      ).length,
      documentKeydown: listenerRecords.filter(
        (record) =>
          record.targetName === "document" && record.type === "keydown",
      ).length,
      documentPointerdown: listenerRecords.filter(
        (record) =>
          record.targetName === "document" &&
          record.type === "pointerdown",
      ).length,
      documentVisibilitychange: listenerRecords.filter(
        (record) =>
          record.targetName === "document" &&
          record.type === "visibilitychange",
      ).length,
    }),
    releaseSnapshot: () => startupRelease?.(),
    holdNextSnapshot() {
      nextSnapshotGate = new Promise((resolve) => {
        nextSnapshotRelease = resolve;
      });
    },
    releaseNextSnapshot: () => nextSnapshotRelease?.(),
    emitStateChanged(revision) {
      const accountId =
        snapshot.account.state === "ready" ||
        snapshot.account.state === "recovery_required"
          ? snapshot.account.accountId
          : null;
      for (const [eventId, callbackId] of listeners) {
        if (listenerEvents.get(eventId) !== "app-state-changed") continue;
        callbacks[callbackId]?.({
          event: "app-state-changed",
          id: eventId,
          payload: {
            revision,
            accountId,
            sessionId: 1,
            full: true,
            fullCause: "command",
            scopes: [],
          },
        });
      }
    },
    emitInvalidated(event) {
      for (const [eventId, callbackId] of listeners) {
        if (listenerEvents.get(eventId) !== "app-state-changed") continue;
        callbacks[callbackId]?.({
          event: "app-state-changed",
          id: eventId,
          payload: structuredClone(event),
        });
      }
    },
    failNext(command, code = "mock_command_failed") {
      failCommand = command;
      failCode = code;
    },
    holdNext(command) {
      let release;
      const promise = new Promise((resolve) => {
        release = resolve;
      });
      pendingHolds.set(command, { promise, release });
    },
    releaseNext(command) {
      pendingHolds.get(command)?.release();
    },
    setNextFriendOutcome(outcome) {
      nextFriendOutcome = structuredClone(outcome);
    },
    setNextRevokeOutcome(outcome) {
      nextRevokeOutcome = structuredClone(outcome);
    },
    setNextDeliveryActionOutcome(outcome) {
      nextDeliveryActionOutcome = structuredClone(outcome);
    },
    setNextPacketOutcome(outcome) {
      nextPacketOutcome = structuredClone(outcome);
    },
    setConversationPages(pages) {
      conversationPages = structuredClone(pages);
    },
    holdNextConversationPage() {
      nextConversationGate = new Promise((resolve) => {
        releaseNextConversation = resolve;
      });
    },
    releaseNextConversationPage() {
      releaseNextConversation?.();
    },
    holdNextRecentActivity() {
      nextActivityGate = new Promise((resolve) => {
        releaseNextActivity = resolve;
      });
    },
    releaseNextRecentActivity() {
      releaseNextActivity?.();
    },
    holdNextFriendRequest() {
      nextFriendRequestGate = new Promise((resolve) => {
        releaseNextFriendRequest = resolve;
      });
    },
    releaseNextFriendRequest() {
      releaseNextFriendRequest?.();
      releaseNextFriendRequest = null;
    },
    holdNextRelationship() {
      nextRelationshipGate = new Promise((resolve) => {
        releaseNextRelationship = resolve;
      });
    },
    releaseNextRelationship() {
      releaseNextRelationship?.();
      releaseNextRelationship = null;
    },
    failNextRelationship(code) {
      nextRelationshipFailure = code;
    },
    setProfile(displayName, revision) {
      snapshot = {
        ...snapshot,
        revision,
        account: {
          ...snapshot.account,
          profile: { ...snapshot.account.profile, displayName, revision },
        },
      };
    },
    setProfileRevisions(displayName, revision, profileRevision) {
      snapshot = {
        ...snapshot,
        revision,
        account: {
          ...snapshot.account,
          profile: {
            ...snapshot.account.profile,
            displayName,
            revision: profileRevision,
          },
        },
      };
    },
    setFriendInvite(friendInvite, revision) {
      snapshot = {
        ...snapshot,
        revision,
        account: {
          ...snapshot.account,
          friendInvite,
        },
      };
    },
    setNetworkState(state, revision) {
      snapshot = {
        ...snapshot,
        revision,
        backend: {
          ...snapshot.backend,
          network: { state },
        },
      };
    },
    setActivity(items, providerItems, revision) {
      activity = structuredClone(items);
      providerActivity = structuredClone(providerItems);
      snapshot = { ...snapshot, revision };
    },
    setActivityPages(pages) {
      activityPages = structuredClone(pages);
    },
    setContentSettings(nextSettings) {
      settings = structuredClone(nextSettings);
    },
    setAccount(accountId, revision) {
      snapshot = {
        ...snapshot,
        revision,
        account: {
          ...snapshot.account,
          accountId,
        },
      };
    },
    setRecovery(revision, restoreStatus = null) {
      snapshot = {
        ...snapshot,
        revision,
        account: {
          state: "recovery_required",
          accountId: snapshot.account.accountId ?? null,
          deviceId: snapshot.account.deviceId ?? null,
          deviceGeneration: snapshot.account.deviceGeneration ?? null,
          backupPending: false,
          ...(restoreStatus === null ? {} : { restoreStatus: structuredClone(restoreStatus) }),
        },
      };
    },
  };
}

// The event names the desktop shell registers once an account is ready,
// mounted unconditionally by `DesktopShell` regardless of which route is
// open: the invalidation stream (`STATE_CHANGED_EVENT`,
// `src/bridge/stateEvents.ts`), Space voice's two events kept for the whole
// session rather than only the Spaces route (plan slice V9,
// `SCOPED_VOICE_CHANGED_EVENT`/`SCOPED_VOICE_SPEAKING_EVENT` in
// `src/bridge/scopedVoiceBridge.ts`, subscribed by
// `src/features/scopedSpaces/useScopedVoiceOwner.ts`), and the relay
// fallback/recovery notice the feedback host mounts unconditionally (plan
// slice N1, `RELAY_STATUS_CHANGED_EVENT` in
// `src/bridge/relaySettingsBridge.ts`, subscribed by
// `src/app/shell/RelayStatusToast.tsx`), and the three events of DM voice
// calls, kept for the whole session so a ring reaches every route (test
// round 1, wave 3: `DM_CALL_CHANGED_EVENT`, `DM_CALL_INCOMING_EVENT` and
// `DM_CALL_ENDED_EVENT` in `src/bridge/dmCallsBridge.ts`, subscribed by
// `src/features/messages/calls/useDmCallOwner.ts`), and the click on a
// system notification (test round 1, T5 follow-up:
// `NOTIFICATION_CLICKED_EVENT` in `src/bridge/notificationBridge.ts`,
// subscribed by `src/app/notifications/NotificationOwner.tsx`).
export const EXPECTED_SHELL_LISTENER_EVENTS = [
  "app-state-changed",
  "dm-call-changed",
  "dm-call-ended",
  "dm-call-incoming",
  "notification-clicked",
  "relay-status-changed",
  "scoped-voice-changed",
  "scoped-voice-speaking",
].sort();

/**
 * Asserts a mock's currently active Tauri event listeners -- event names as
 * `__HUB_TEST__.listenerEventNames()` reports them -- are exactly the
 * shell's expected startup set, each registered once. Comparing the sorted
 * names against the expected set catches both a leaked duplicate
 * subscription (an extra entry) and a missing one in the same assertion.
 */
export function assertShellListeners(eventNames, context) {
  const sorted = [...eventNames].sort();
  assert.deepEqual(
    sorted,
    EXPECTED_SHELL_LISTENER_EVENTS,
    `${context}: active listeners were ${JSON.stringify(sorted)}, expected exactly one each of ${JSON.stringify(EXPECTED_SHELL_LISTENER_EVENTS)}`,
  );
}

export function mockState() {
  const accountA = "a".repeat(64);
  const accountB = "b".repeat(64);
  return {
    snapshot: {
      revision: 7,
      backend: {
        storeOpen: true,
        schemaVersion: 20,
        supportedSchemaVersion: 20,
        contentStorageDegraded: false,
        network: { state: "ready" },
        mailbox: { state: "ready" },
      },
      account: {
        state: "ready",
        accountId: accountA,
        deviceId: "d".repeat(64),
        deviceGeneration: 1,
        profile: {
          displayName: "Deniz",
          about: "P2P builder",
          status: "Online",
          hasAvatar: false,
          photoHash: null,
          banner: null,
          automated: false,
          revision: 2,
        },
        friendInvite: "hub1-friend-code-demo",
        contacts: [
          {
            accountId: accountB,
            state: "accepted",
            requestId: null,
            canAccept: false,
            canIgnore: false,
            canBlock: true,
            profile: {
              displayName: "Ada",
              about: "Distributed systems",
              status: "Ready",
              hasAvatar: false,
              photoHash: null,
              banner: null,
              automated: false,
              revision: 3,
            },
          },
          {
            accountId: "c".repeat(64),
            state: "pending",
            requestId: hexId("request-1").slice(0, 32),
            canAccept: true,
            canIgnore: true,
            canBlock: true,
            profile: {
              displayName: "Mert",
              about: "Pending private about",
              status: "Pending private status",
              hasAvatar: false,
              photoHash: null,
              banner: null,
              automated: false,
              revision: 1,
            },
          },
          {
            accountId: "8".repeat(64),
            state: "ignored",
            requestId: null,
            canAccept: false,
            canIgnore: false,
            canBlock: true,
            profile: {
              displayName: "Ipek",
              about: "Ignored profile detail",
              status: "Away",
              hasAvatar: true,
              photoHash: null,
              banner: null,
              automated: false,
              revision: 1,
            },
          },
          {
            accountId: "9".repeat(64),
            state: "blocked",
            requestId: null,
            canAccept: false,
            canIgnore: false,
            canBlock: false,
            profile: null,
          },
        ],
        devices: {
          manifestId: hexId("manifest-1"),
          items: [
            {
              deviceId: "d".repeat(64),
              deviceGeneration: 1,
              status: "active",
              isLocal: true,
              name: null, platform: null, addedAtMs: null, lastActiveAtMs: null,
              unused: false, unseenSinceRestore: false, inactive: false,
              irohEndpointId: "e".repeat(64),
            },
            {
              deviceId: "f".repeat(64),
              deviceGeneration: 2,
              status: "active",
              isLocal: false,
              name: null, platform: null, addedAtMs: null, lastActiveAtMs: null,
              unused: false, unseenSinceRestore: false, inactive: false,
              irohEndpointId: "1".repeat(64),
            },
          ],
        },
        isAdmin: true,
        backupPending: false,
      },
    },
    conversationPages: mockConversationPages(accountB),
    activity: [
      {
        deliveryId: hexId("delivery-1").slice(0, 32),
        packetId: hexId("packet-1"),
        localDeviceId: "d".repeat(64),
        localDeviceGeneration: 1,
        direction: "outgoing",
        peerAccountId: accountB,
        deliveryRevision: 1,
        packetKind: "generic",
        contentType: "text/plain; charset=utf-8",
        byteCount: 96,
        createdAtMs: Date.now(),
        state: "received",
        localDelivery: {
          attemptCount: 1,
          lastAttemptAtMs: Date.now(),
          nextRetryAtMs: null,
          terminalAtMs: Date.now(),
        },
      },
    ],
    settings: {
      revision: 7,
      policyRevision: 1,
      enabled: true,
      paused: false,
      maxDiskBytes: 1_073_741_824,
      maxContentCount: 100,
      maxServeConcurrency: 4,
      maxUploadBytesPerSecond: 8_388_608,
      networkCondition: "allow_unknown",
      batteryCondition: "allow_unknown",
      networkSignal: "allowed",
      batterySignal: "unknown",
      ciphertextBytes: 262_144,
      contentCount: 2,
      freeDiskBytes: 16_106_127_360,
      ownCiphertextBytes: 131_072,
      ownContentCount: 1,
      receivedCiphertextBytes: 0,
      receivedContentCount: 0,
      decision: "allowed",
    },
  };
}

function mockConversationPages(peerAccountId) {
  return [
    {
      beforeSeq: null,
      response: {
        revision: 7,
        messages: [12, 11, 10, 9, 8, 7, 6].map((sequence) =>
          mockConversationMessage(peerAccountId, sequence),
        ),
        nextBeforeSeq: "6",
        readThroughSeq: "7",
        readThroughCreatedAtMs: null,
      },
    },
    {
      beforeSeq: "6",
      response: {
        revision: 7,
        messages: [6, 5, 4, 3, 2, 1].map((sequence) =>
          mockConversationMessage(peerAccountId, sequence),
        ),
        nextBeforeSeq: null,
        readThroughSeq: "7",
        readThroughCreatedAtMs: null,
      },
    },
  ];
}

function mockConversationMessage(peerAccountId, sequence) {
  return {
    direction: sequence % 3 === 0 ? "outgoing" : "incoming",
    peerAccountId,
    deliveryId: hexId(`message-delivery-${sequence}`).slice(0, 32),
    packetId: hexId(`message-packet-${sequence}`),
    createdAtMs: 1_784_900_000_000 + sequence * 60_000,
    admittedAtMs: 1_784_900_000_500 + sequence * 60_000,
    archiveSeq: String(sequence),
    pageCursor: String(sequence), editedAtMs: null, unreadable: false, reactions: [],
    replyTo: null, attachments: [],
    text: `Private message ${sequence} from encrypted local history`,
  };
}
