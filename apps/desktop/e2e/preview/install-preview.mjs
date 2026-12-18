// Installs the preview's mocked Tauri backend in the page, before the app
// mounts (`src/dev/previewBackend.ts`, dev-only): the shared mock
// (`installTauriMock`) for the account, friends, activity and settings
// commands, falling through to the scoped backend for everything it does not
// know; per-friend direct messages in front of it; the scenario's read delay;
// a clock anchored at the fixtures' base time so every screenshot shows the
// same times; and the ticker that moves the voice speaking set on.

import { installTauriMock } from "../product-shell-mock.mjs";
import { seedTimelineHistory, timelineHistoryProbe } from "./timeline-history-backend.mjs";
import { createAppLockBackend, readLockParams } from "./app-lock-backend.mjs";
import { createChatLockBackend } from "./chat-lock-backend.mjs";
import { stagePastedPiece } from "./composer-attachments.mjs";
import { createDeadhandBackend, readDeadhandParams } from "./deadhand-backend.mjs";
import { applyRestoreParams, createRestoreBackend, readRestoreParams } from "./restore-backend.mjs";
import { createDirectMessageBackend } from "./dm-backend.mjs";
import { createDmHistoryShareBackend } from "./dm-history-share-backend.mjs";
import { BASE_TIME_MS, hexId, previewAccountKey } from "./ids.mjs";
import { createPairingBackend } from "./pairing-backend.mjs";
import { createPendingSendsBackend } from "./pending-sends-backend.mjs";
import { buildPreviewWorld } from "./scenarios.mjs";
import { createSalvageBackend } from "./salvage-backend.mjs";
import { createScopedBackend } from "./scoped-backend.mjs";
import { installScreenShareFakes } from "./screen-share-page.mjs";
import { createSyncStatusBackend } from "./sync-status-backend.mjs";
import { createWebxdcBackend, seedWebxdcMessages, seededWebxdcInstances } from "./webxdc-backend.mjs";
import { LOCAL_ACCOUNT_ID } from "./fixtures/people.mjs";

/** How often the speaking set moves on: well under the backend's ten times a second. */
const SPEAKING_TICK_MS = 650;

/** The baseline simulated read latency (`product-shell-mock.mjs`'s `initial.latencyMs`); jittered, not flat. */
const DEFAULT_LATENCY_MS = 60;

/** Makes `Date` start at `baseMs` and run on from there in real time. */
function anchorClock(baseMs) {
  const NativeDate = Date;
  const offset = baseMs - NativeDate.now();
  class PreviewDate extends NativeDate {
    constructor(...args) {
      if (args.length === 0) {
        super(NativeDate.now() + offset);
      } else {
        super(...args);
      }
    }

    static now() {
      return NativeDate.now() + offset;
    }
  }
  window.Date = PreviewDate;
}

function isInstant(command) {
  return command.startsWith("plugin:") || command === "get_app_snapshot";
}

/**
 * `scenario` is a resolved scenario name; `delayMs` (or `null`) overrides the
 * scenario's read delay; `liveClock` keeps the real clock; `crowd` adds the
 * 30 Spaces of fixtures/crowd.mjs; `voiceIdle` is a mockup world's own "not
 * joined voice yet" moment (`ScenarioCatalogueEntry`'s own field). Answers
 * the route the scenario opens when the URL names none.
 */
export function installPreviewBackend({ scenario, previewId, delayMs, liveClock, crowd, voiceIdle, salvage: salvageWorld, pairingApproval, pairingInvitation }) {
  if (!liveClock) anchorClock(BASE_TIME_MS);
  const world = buildPreviewWorld(scenario, {
    ...(delayMs === null ? {} : { delayMs }),
    crowd,
    voiceIdle,
    salvage: salvageWorld,
  });
  if (previewId === "timeline-history-dm" || previewId === "timeline-history-space") seedTimelineHistory(world);
  if (typeof previewId === "string" && previewId.startsWith("history-share")) {
    // The restore hint is a restored device's one-line offer; every share scenario is one.
    world.snapshot.account.restoredAtMs = BASE_TIME_MS - 2 * 3_600_000;
  }
  // Mini apps (note 33, S4): every `webxdc-*` scenario carries two app messages in Kenji's chat.
  if (typeof previewId === "string" && previewId.startsWith("webxdc")) {
    seedWebxdcMessages(world);
    // 2026-11-23: the safety gate's stored state. `webxdc=gate` starts before the introduction,
    // `webxdc=intro-accepted` after it (the trust card shows); every other webxdc world trusts the
    // seeded apps, so its own screen opens as before.
    const webxdcMode = new URLSearchParams(window.location.search).get("webxdc");
    if (webxdcMode !== "gate") {
      const trusted = webxdcMode === "intro-accepted" || webxdcMode === "catalog-trust" ? {} : {
        [hexId("bundle:checklist.xdc")]: { name: "Checklist" },
        [hexId("bundle:tictactoe.xdc")]: { name: "Tic-tac-toe" },
        [hexId("bundle:channel:checklist")]: { name: "Shared checklist" },
        [hexId("bundle:chess")]: { name: "Chess" },
        [hexId("bundle:events.xdc")]: { name: "Events" },
      };
      window.localStorage.setItem(previewAccountKey("hub.webxdc.trust.v1"),
        JSON.stringify({ version: 1, intro: true, apps: trusted }));
      // `webxdc=catalog-trust`: the first app's own note says it came from the signed catalog,
      // which is what the trust card's badge reads.
      if (webxdcMode === "catalog-trust") {
        const checklist = seededWebxdcInstances(world, LOCAL_ACCOUNT_ID)
          .find((instance) => instance.bundleFileName === "checklist.xdc");
        if (checklist !== undefined) {
          window.localStorage.setItem(previewAccountKey("hub.webxdc.catalog-sources.v1"), JSON.stringify({
            version: 1,
            sources: {
              [checklist.instance]: {
                appId: "org.yappers.checklist",
                version: "1.0.0",
                sha256: hexId("sha:checklist"),
                keyFingerprint: "b3c9 41e0 7a2d 5f18",
              },
            },
          }));
        }
      }
    }
  }
  // S7r2: the runner's Live badge comes from a host event; `host` exists once the mock installs.
  const webxdc = createWebxdcBackend({
    world,
    localAccountId: LOCAL_ACCOUNT_ID,
    params: new URLSearchParams(window.location.search),
    emit: (event, payload) => host?.emit(event, payload),
  });
  // The restore step and the clock notice (#32/#34/#37): `?restore=`, `?unusedDevices=1`, `?clockOffset=`.
  const restoreParams = readRestoreParams(window.location.search);
  applyRestoreParams(world, restoreParams);
  let host = null;
  let scoped = null;
  installTauriMock({
    snapshot: world.snapshot,
    pairingApproval,
    pairingInvitation,
    activity: world.activity,
    providerActivity: world.providerActivity,
    activityPages: [],
    conversationPages: [],
    settings: world.contentSettings,
    handoffMode: world.handoffMode,
    holdSnapshot: world.holdSnapshot,
    photos: world.photos,
    latencyMs: DEFAULT_LATENCY_MS,
    createFallback(mockHost) {
      host = {
        ...mockHost,
        schedule: (callback, delay) => window.setTimeout(callback, delay),
      };
      scoped = createScopedBackend(world, host);
      return (command, args) => scoped.invoke(command, args);
    },
  });

  // installTauriMock has no return value of its own; its control surface
  // (setActivity, emitStateChanged...) is window.__HUB_TEST__, which it sets
  // as a side effect before this call returns. A direct-message send uses
  // setActivity/emitStateChanged to add its own activity item and step it
  // (dm-backend.mjs's own comment on why: get_conversation_page's own
  // message shape carries no delivery state, so the real projection reads
  // it from here instead, the same way it reads a scoped message's delivery
  // from the scoped backend's events).
  const directMessages = createDirectMessageBackend(world, host, window.__HUB_TEST__);
  const timelineProbe = world.timelineHistory ? timelineHistoryProbe(directMessages, scoped) : null;
  if (timelineProbe !== null) window.__HUB_TIMELINE_TEST__ = timelineProbe;
  const historyShare = createDmHistoryShareBackend(previewId);
  const pairing = createPairingBackend();
  const pendingSends = createPendingSendsBackend();
  const salvage = createSalvageBackend(world);
  const syncStatus = createSyncStatusBackend({
    emit: host.emit,
    state: new URLSearchParams(window.location.search).get("syncState") ?? "idle",
  });
  if (world.salvage?.autoOffer === true) {
    window.localStorage.setItem(previewAccountKey("hub.recovery.offer.v1"), "pending");
  }
  // The device's app password and lock (test round 1, T30); `?lock=` picks where it starts.
  const appLock = createAppLockBackend({
    emit: host.emit,
    params: readLockParams(window.location.search),
  });
  const chatLockScenario = new URLSearchParams(window.location.search).get("scenario") ?? "";
  const chatLock = createChatLockBackend({ emit: host.emit, scenario: chatLockScenario });
  // The deadhand pack (test round 1, T44) sits on the lock: it answers first, and hands the app
  // lock's own commands on. A wipe hides the page, as the window hides while the app restarts.
  const deadhand = createDeadhandBackend({
    emit: host.emit,
    appLock,
    params: readDeadhandParams(window.location.search),
    onWipe: () => {
      document.documentElement.setAttribute("data-preview-wiped", "");
      document.documentElement.style.visibility = "hidden";
    },
  });
  // The webview's screen capture and the frames of a stream someone else shares (T13), and the
  // system permission probe a call start makes (#187).
  installScreenShareFakes(world.dmCall?.permissions);
  // `?startupError=<code>`: the store did not open (a stale store's `store_schema_reset_required`,
  // say), so the snapshot and the lock status both refuse with that code, as the desktop does.
  const startupError = new URLSearchParams(window.location.search).get("startupError");
  const internals = window.__TAURI_INTERNALS__;
  const mockInvoke = internals.invoke;
  const restore = createRestoreBackend({
    params: restoreParams,
    world,
    revoke: (deviceId, deviceGeneration) => mockInvoke("revoke_device", { deviceId, deviceGeneration }),
  });
  internals.invoke = async (command, args = {}, options = {}) => {
    if (command === "stage_pasted_attachment") {
      return stagePastedPiece(args, options, (pasted) => pasted.kind === "dm"
        ? directMessages.invoke("stage_pasted_dm_attachment", pasted)
        : scoped.invoke("stage_pasted_space_attachment", pasted));
    }
    if (command === "get_startup_phase") return scenario === "startup-optimizing" ? "optimizing_storage" : null;
    if (command === "remove_download") {
      const hex = (bytes) => bytes.map((byte) => byte.toString(16).padStart(2, "0")).join("");
      const ids = (args.target.dm ?? args.target.space).map(hex);
      return args.target.dm ? directMessages.invoke(command, { peerAccountId: ids[0], deliveryId: ids[1], contentId: ids[2], expected: args.expected }) :
        scoped.invoke(command, { spaceId: ids[0], channelId: ids[1], createOperationId: ids[2], originOperationId: ids[3], expected: args.expected });
    }
    if (scenario === "downloads" && command === "dm_shared_content" && args.kind === "media" && args.beforeSeq === null) {
      return { entries: [], nextBeforeSeq: "99999" }; // Empty pages must not end a scan.
    }
    if (startupError !== null && (command === "get_app_snapshot" || command === "app_password_status")) {
      throw { code: startupError };
    }
    if (command === "sync_status") return syncStatus.status();
    if (webxdc.handles(command)) return webxdc.invoke(command, args);
    if (historyShare.handles(command)) return historyShare.invoke(command, args);
    if (pendingSends.handles(command)) return pendingSends.invoke(command,args);
    if (salvage.handles(command)) return salvage.invoke(command, args);
    if (world.delayMs > 0 && !isInstant(command)) {
      await new Promise((resolve) => window.setTimeout(resolve, world.delayMs));
    }
    // Screen sharing answers at once: a frame is pushed every few tens of milliseconds, and a
    // read latency in front of each would be a stalled encoder, not a slow network.
    if (command.startsWith("screen_share_")) return scoped.invoke(command, args);
    // The device-message cleanup (count, then delete): twelve messages in any window.
    if (command === "count_device_messages" || command === "delete_device_messages") {
      await new Promise((resolve) => window.setTimeout(resolve, 400));
      return 12;
    }
    if (restore.handles(command)) return restore.invoke(command, args);
    if (pairing.handles(command)) return pairing.invoke(command, args);
    if (deadhand.handles(command)) return deadhand.invoke(command, args);
    if (appLock.handles(command)) return appLock.invoke(command, args);
    if (chatLock.handles(command)) return chatLock.invoke(command, args);
    if (command.startsWith("attachment_") && args.target !== undefined) {
      return args.target.kind === "directMessage"
        ? directMessages.invoke(command, args) : scoped.invoke(command, args);
    }
    const timelineDirection = timelineProbe === null ? null : await timelineProbe.beforeRead(command, args);
    const result = await (directMessages.handles(command)
      ? directMessages.invoke(command, args)
      : mockInvoke(command, args));
    if (timelineProbe !== null) await timelineProbe.afterRead(command, args, result);
    timelineProbe?.completedRead(timelineDirection);
    if ((command === 'send_direct_message' || command === 'scoped_send_message' || command === 'dm_send_attachments' || command === 'scoped_send_attachments') && args.requestId) {
      pendingSends.committed(args.requestId);
    }
    if (command === "get_dm_summary_pages") return chatLock.applySummaryRows(result);
    if (command === "get_conversation_page" || command === "get_conversation_page_around") {
      return chatLock.applyConversation(args.peerAccountId, result);
    }
    if (command === "scoped_list_groups") return chatLock.applyGroups(result);
    if (command === "scoped_groups_page") return { ...result, groups: chatLock.applyGroups(result.groups) };
    if (command === "scoped_group_info") return chatLock.applyGroup(result);
    if (command === "scoped_channel_messages" || command === "scoped_channel_messages_around") {
      return chatLock.applyChannelPage(args.spaceId, result);
    }
    return result;
  };
  window.setInterval(() => scoped.tick(), SPEAKING_TICK_MS);
  // `network-cold-start` (C27): the stopped first snapshot's network runs after a while.
  if (world.networkReadyAfterMs !== null) {
    window.setTimeout(() => {
      world.networkStarting = false;
      const revision = host.revision() + 1;
      window.__HUB_TEST__.setNetworkState("ready", revision);
      window.__HUB_TEST__.emitStateChanged(revision);
    }, world.networkReadyAfterMs);
  }
  // For poking at the preview from the devtools console, and for a
  // scenario's steps to pick a pairing script before starting one.
  window.__HUB_PREVIEW__ = { scenario, backend: scoped, pairing, appLock, deadhand, restore, salvage, syncStatus };
  return { defaultRoute: world.defaultRoute };
}
