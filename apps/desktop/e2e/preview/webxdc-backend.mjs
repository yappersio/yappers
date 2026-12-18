// Mini apps in the preview (note 33, S4): the `webxdc_*` and `webxdc_catalog_*` commands, two app
// messages in Kenji's conversation for every `webxdc-*` scenario, and a stand-in for the host's
// native view. The real view is a child window the DOM cannot draw over; the stand-in is a fixed
// element above every layer, moved by `webxdc_set_bounds` and hidden by `webxdc_set_visible`, so a
// capture shows exactly what the native view would cover. Its content is a plain mock app in its
// own neutral colours: the app's pixels, not the look's.
//
// URL parameters: `webxdc=unavailable` (a platform that cannot run apps), `webxdc=webview-outdated`
// (an Android System WebView too old for the app view), `catalog=confirmed`
// (the account already answered the GitHub notice), `approom=empty` (S6: Tokyo's app room has no
// app yet), `approom=ledger` (its app is a ledger), `approom=member` (the reader cannot set apps).
// 2026-11-29: `yapp=events` adds a pinned Events message to Kenji's chat (its manifest asks for
// notifications), `bring=1` adds replies to two Yapp messages (Bring back to chat), `pins=yapps` pins #general's Checklist, and `notify=granted|denied|off` is the
// Events Yapp's permission (default: never asked).

import { decodeBinaryArgs } from "./binary-args.mjs";
import { dmContentId } from "./dm-files-backend.mjs";
import { accountId, categoryId, channelId, hexId, spaceId } from "./ids.mjs";
import { messageRecord } from "./scoped-state.mjs";

const KENJI = accountId("kenji");
const VIEW_ID = "hub-preview-webxdc-view";

/** S6: Tokyo's app room, as its route names it. */
export const TOKYO_APP_ROOM = "chess-club";

/**
 * Adds the two app messages to Kenji's conversation (they land after his last message), one to
 * Tokyo's #general (S5: a channel's app), and Tokyo's app room #chess-club (S6).
 */
export function seedWebxdcMessages(world) {
  const tokyo = world.spaces?.find((space) => space.spaceId === spaceId("tokyo"));
  const general = tokyo?.channels.find((channel) => channel.channelId === channelId("tokyo", "general"));
  if (tokyo !== undefined && general !== undefined) {
    tokyo.channels.push({
      ...general,
      channelId: channelId("tokyo", TOKYO_APP_ROOM),
      name: TOKYO_APP_ROOM,
      channelType: "app",
      categoryId: categoryId("tokyo", "chat"),
      topic: null,
      unreadCount: 0,
      removedMemberMayRead: false,
      // 4.8: the room's chat beside its Yapp is #general.
      chatChannelId: general.channelId,
      messages: [],
      participants: [],
    });
  }
  if (general !== undefined) {
    general.messages.push(messageRecord("tokyo", "general", world.localKey, general.messages.length, [
      "aiko", 10, "Checklist for Saturday", {
        attachments: [{ file: "checklist.xdc", type: "application/zip", bytes: 18_432, state: "available" }],
      },
    ]));
  }
  const history = world.directMessages[KENJI];
  if (history === undefined) return;
  history.messages.push(
    ["in", 15, "Made us a list for Saturday", [{ file: "checklist.xdc", type: "application/zip", bytes: 62_743, state: "available" }]],
    ["out", 12, "Rematch tonight?", [{ file: "tictactoe.xdc", type: "application/zip", bytes: 18_211, state: "available" }]],
  );
  const params = new URLSearchParams(window.location.search);
  if (params.get("bring") === "1") {
    // 2026-12-10: "Bring back to chat" sent replies to the Tic-tac-toe and Checklist messages.
    const checklist = history.messages.length - 2;
    const ticTacToe = history.messages.length - 1;
    history.messages.push(
      ["out", 4, "Let's continue with Tic-tac-toe", undefined, ticTacToe],
      ["in", 2, "Your move!", undefined, checklist],
    );
  }
  if (params.get("yapp") === "events") {
    history.messages.push(
      ["in", 8, "Board games on Saturday?", [{ file: "events.xdc", type: "application/zip", bytes: 18_767, state: "available" }]],
    );
    world.dmPinned = { ...(world.dmPinned ?? {}), [KENJI]: [history.messages.length - 1] };
  }
  if (params.get("pins") === "yapps") {
    const app = general?.messages.at(-1);
    if (app !== undefined) app.pinned = true;
  }
}

function deliveryIdFor(peerAccountId, seq) {
  return hexId(`delivery:${peerAccountId}:${seq}`).slice(0, 32);
}

const APPS = {
  "checklist.xdc": { name: "Checklist", summary: "3 of 5 done · next: rain jackets", updates: 14, bytes: 3_412 },
  "tictactoe.xdc": { name: "Tic-tac-toe", summary: null, updates: 0, bytes: 0 },
  "events.xdc": { name: "Events", summary: "Sat 17:00 · Moda · 12 going", updates: 13, bytes: 2_210 },
};

/** What each app's manifest says about itself (`webxdc_manifest`); Events asks for notifications. */
function manifestOf(fileName) {
  const events = fileName === "events.xdc";
  return {
    description: events ? "Set a time and place, see who's going, get a reminder and export it to your calendar." : null,
    author: "Yappers",
    homepage: "https://yappers.io/yapps/",
    categories: events ? ["social", "productivity"] : ["productivity"],
    l10n: {},
    storageQuotaBytes: null,
    permissions: events ? ["notifications"] : [],
  };
}

export function seededWebxdcInstances(world, localAccountId) {
  const history = world.directMessages[KENJI];
  if (history === undefined) return [];
  return history.messages.flatMap(([direction, , , files], index) => {
    const bundle = files?.find((file) => file.file.endsWith(".xdc"));
    if (bundle === undefined) return [];
    const app = APPS[bundle.file];
    const seq = index + 1;
    return [{
      instance: hexId(`webxdc:${seq}`).slice(0, 32),
      peerAccountId: KENJI,
      createdBy: direction === "out" ? localAccountId : KENJI,
      context: "dm",
      manifestName: app.name,
      iconHash: null,
      bundleHash: hexId(`bundle:${bundle.file}`),
      deliveryId: deliveryIdFor(KENJI, seq),
      bundleContentId: dmContentId(KENJI, seq, 0),
      bundleFileName: bundle.file,
      bundleBytes: bundle.bytes,
      lastSerial: app.updates,
      lastSeenSerial: app.updates,
      summary: app.summary,
      needsNewer: false,
    }];
  });
}

const CATALOG = {
  apps: [
    {
      id: "org.yappers.checklist",
      name: { en: "Checklist", tr: "Yapılacaklar" },
      description: { en: "A shared list for a group: add, tick and reorder together.", tr: "Bir grup için ortak liste: birlikte ekle, işaretle ve sırala." },
      icon: "https://raw.githubusercontent.com/yappers/yappers-apps/main/icons/checklist.png",
      version: "1.0.0",
      url: "https://github.com/yappers/yappers-apps/releases/download/apps-v1/checklist.xdc",
      sha256: hexId("sha:checklist"),
      size: 62_743,
      licence: "MIT",
      source: "https://github.com/yappers/yappers-apps/tree/main/apps/checklist",
      minApi: 1,
      supported: true,
    },
    {
      id: "org.yappers.tictactoe",
      name: { en: "Tic-tac-toe", tr: "XOX" },
      description: { en: "Two players, one board, turns checked by sender.", tr: "İki oyuncu, tek tahta, sıra gönderene göre denetlenir." },
      icon: "https://raw.githubusercontent.com/yappers/yappers-apps/main/icons/tictactoe.png",
      version: "1.0.0",
      url: "https://github.com/yappers/yappers-apps/releases/download/apps-v1/tictactoe.xdc",
      sha256: hexId("sha:ttt"),
      size: 18_211,
      licence: "MIT",
      source: "https://github.com/yappers/yappers-apps/tree/main/apps/tictactoe",
      minApi: 1,
      supported: true,
    },
    {
      id: "org.webxdc.poll",
      name: { en: "Poll", tr: "Anket" },
      description: { en: "Ask a question, everyone votes.", tr: "Bir soru sor, herkes oy versin." },
      icon: "https://raw.githubusercontent.com/yappers/yappers-apps/main/icons/poll.png",
      version: "2.1.0",
      url: "https://github.com/yappers/yappers-apps/releases/download/apps-v1/poll.xdc",
      sha256: hexId("sha:poll"),
      size: 6_624,
      licence: "MPL-2.0",
      source: "https://codeberg.org/webxdc/poll",
      minApi: 1,
      supported: true,
    },
    {
      id: "org.webxdc.tower",
      name: { en: "Tower builder", tr: "Kule kurucu" },
      description: { en: "Build one tall tower together.", tr: "Birlikte tek bir yüksek kule kurun." },
      icon: "https://raw.githubusercontent.com/yappers/yappers-apps/main/icons/tower.png",
      version: "3.0.0",
      url: "https://github.com/yappers/yappers-apps/releases/download/apps-v1/tower.xdc",
      sha256: hexId("sha:tower"),
      size: 524_687,
      licence: "MIT",
      source: "https://codeberg.org/webxdc/tower-builder",
      minApi: 2,
      supported: false,
    },
  ],
  catalogSha256: hexId("catalog"),
  keyFingerprint: "b3c9 41e0 7a2d 5f18",
};

/** Round B: the official Yapps shipped inside the app (`src-tauri/yapps/*.xdc`). */
const OFFICIAL_YAPPS = [
  { id: hexId("official:checklist"), name: "Checklist", description: "A shared checklist for everyone in this chat.", fileName: "checklist.xdc", size: 9_664 },
  { id: hexId("official:tictactoe"), name: "Tic-tac-toe", description: "Play noughts and crosses with a friend, one move at a time.", fileName: "tictactoe.xdc", size: 11_857 },
];

/** The stand-in app's markup: a checklist or a board, in the app's own plain colours. */
function mockApp(fileName) {
  const box = "font:14px/1.4 system-ui,sans-serif;color:#1d2330;background:#f6f7f9;height:100%;padding:16px;box-sizing:border-box;";
  if (fileName === "events.xdc") {
    const people = (names) => names.map((name) => `<li style="padding:2px 0">${name}</li>`).join("");
    const choice = (label, on) => `<span style="flex:1;text-align:center;padding:8px;border-radius:10px;border:1px solid ${on ? "#5b3fd1" : "#dcd8ea"};background:${on ? "#ece7ff" : "transparent"};font-weight:600">${label}</span>`;
    return `<div style="${box}background:#f5f4fb"><div style="font-weight:700;font-size:20px;margin-bottom:12px">Events</div><div style="background:#fff;border:1px solid #dcd8ea;border-radius:12px;padding:14px;display:grid;gap:8px"><div style="font-weight:700;font-size:18px">Board games night</div><div style="font-weight:600">Saturday, 5 December 2026 at 17:00 (GMT+3)</div><div>Moda</div><div style="color:#5e5a74;font-size:13px">Organized by Kenji</div><div style="display:flex;gap:8px">${choice("Going", true)}${choice("Maybe", false)}${choice("Can't go", false)}</div><div style="display:grid;grid-template-columns:repeat(3,1fr);gap:8px;font-size:13px"><div><b>Going · 12</b><ul style="list-style:none;margin:4px 0 0;padding:0">${people(["Ada", "Aiko", "Deniz", "Emre"])}</ul></div><div><b>Maybe · 2</b><ul style="list-style:none;margin:4px 0 0;padding:0">${people(["Mina", "Tom"])}</ul></div><div><b>Can't go · 1</b><ul style="list-style:none;margin:4px 0 0;padding:0">${people(["Sara"])}</ul></div></div><div style="display:flex;gap:8px;flex-wrap:wrap"><span style="padding:8px 14px;border-radius:12px;border:1px solid #5b3fd1;background:#ece7ff;font-weight:600">Reminder set</span><span style="padding:8px 14px;border-radius:12px;border:1px solid #dcd8ea;font-weight:600">Export .ics</span></div></div></div>`;
  }
  if (fileName === "tictactoe.xdc") {
    const cells = ["X", "O", "", "", "X", "", "O", "", ""].map((mark) =>
      `<div style="display:grid;place-items:center;background:#fff;border-radius:8px;font-size:32px;font-weight:700;color:${mark === "X" ? "#2f6fdb" : "#d9483b"}">${mark}</div>`).join("");
    return `<div style="${box}"><div style="font-weight:600;margin-bottom:12px">Your turn (X)</div><div style="display:grid;grid-template-columns:repeat(3,72px);grid-template-rows:repeat(3,72px);gap:6px">${cells}</div></div>`;
  }
  const items = [["Trail map", true], ["Water filter", true], ["Snacks", true], ["Rain jackets", false], ["First aid kit", false]]
    .map(([label, done]) => `<li style="display:flex;gap:10px;align-items:center;padding:8px 10px;background:#fff;border-radius:8px;margin-bottom:6px"><span style="width:18px;height:18px;border-radius:5px;border:2px solid #2f6fdb;background:${done ? "#2f6fdb" : "transparent"}"></span><span style="${done ? "text-decoration:line-through;color:#7a8394" : ""}">${label}</span></li>`).join("");
  return `<div style="${box}"><div style="font-weight:600;font-size:16px;margin-bottom:4px">Saturday hike</div><div style="color:#7a8394;margin-bottom:12px">3 of 5 done</div><ul style="list-style:none;margin:0;padding:0">${items}</ul></div>`;
}

export function createWebxdcBackend({ world, localAccountId, params, emit }) {
  // S7r2: `?realtime=live|full|busy` -- the opened app joins its live session, or is refused.
  const realtime = params.get("realtime");
  // `?webxdc=webview-outdated`: an Android whose System WebView is too old for the app view.
  const outdated = params.get("webxdc") === "webview-outdated";
  const available = params.get("webxdc") !== "unavailable" && !outdated;
  // `?webxdc=engine-check`: the engine self-test could not finish (owner bug 2026-12-04); the open
  // is refused with its own code and the status carries what the engine said.
  const engineCheck = params.get("webxdc") === "engine-check";
  let failureDetail = null;
  let ipConfirmed = params.get("catalog") === "confirmed";
  // Round B: My Yapps starts with one Yapp from the catalog and one from a file (`?myYapps=none`: empty).
  let myYapps = params.get("myYapps") === "none" ? [] : [
    { id: hexId("yapp:poll"), name: "Quick poll", description: null, fileName: "quick-poll.xdc", size: 8_412,
      version: "1.2.0", source: { kind: "catalog", appId: "quick-poll" }, addedAtMs: Date.now() - 86_400_000 },
    { id: hexId("yapp:board"), name: "Sticky board", description: null, fileName: "sticky-board.xdc", size: 23_110,
      version: null, source: { kind: "file" }, addedAtMs: Date.now() - 3 * 86_400_000 },
  ];
  let pendingLink = null;
  function keepYapp(name, fileName, size, version, source) {
    const yapp = { id: hexId(`yapp:${fileName}`), name, description: null, fileName, size, version, source, addedAtMs: Date.now() };
    myYapps = [yapp, ...myYapps.filter((item) => item.id !== yapp.id)];
    return structuredClone(yapp);
  }
  let instances = seededWebxdcInstances(world, localAccountId);
  // 2026-11-29: the Events Yapp's permission and the Settings switch.
  let eventsPermission = params.get("notify") ?? "prompt";
  let notificationsEnabled = eventsPermission !== "off";
  const permissionsOf = (bundleHash) => ({
    notifications: !notificationsEnabled ? "off"
      : bundleHash === hexId("bundle:events.xdc") ? (eventsPermission === "off" ? "prompt" : eventsPermission) : "prompt",
  });
  let open = null;
  let visible = false;

  function refuse(code) {
    throw { code };
  }

  function status() {
    return {
      available,
      platform: "windows",
      reason: available ? null : "unavailable",
      reasonCode: outdated ? "webview_outdated" : null,
      failureDetail,
      networkBlock: available ? "proxy" : "none",
      open: open !== null,
      visible: open !== null && visible,
      nativeVisible: open !== null && visible,
      instance: open?.instance.instance ?? null,
      account: open === null ? null : localAccountId,
      peerAccount: open?.instance.peerAccountId ?? null,
      context: open === null ? null : open.instance.context,
      canWrite: open !== null,
      manifestName: open?.instance.manifestName ?? null,
      viewUrl: null,
      bridgeMessages: 0,
      dropped: 0,
      lastDropped: "",
      rateLimited: 0,
      updates: 0,
      lastSerial: 0,
      lastSeenSerial: 0,
      heartbeats: 0,
      storageBytes: open === null ? 0 : 1_284,
      storageError: false,
      proxyPort: null,
      proxyConnections: 0,
      dataDirRemoved: null,
      inPrivate: null,
      contentRules: null,
      pageLoads: [],
      refusedNavigations: [],
      refusedNewWindows: [],
      refusedDownloads: [],
    };
  }

  /** The native view's stand-in: above every DOM layer, as a child window is. */
  function drawView() {
    let view = document.getElementById(VIEW_ID);
    if (open === null) {
      view?.remove();
      return;
    }
    if (view === null) {
      view = document.createElement("div");
      view.id = VIEW_ID;
      view.setAttribute("data-preview-webxdc-view", "");
      view.setAttribute("aria-hidden", "true");
      document.body.append(view);
    }
    const { x, y, width, height } = open.rect;
    view.style.cssText = `position:fixed;left:${x}px;top:${y}px;width:${width}px;height:${height}px;z-index:2147483000;overflow:hidden;display:${visible ? "block" : "none"}`;
    view.innerHTML = mockApp(open.instance.bundleFileName);
  }

  /** Webxdc S5: every channel message carrying a `.xdc` the timeline asks about starts an app here. */
  const channelApps = new Map();
  function channelApp({ roomId, channelId, operationId }, bundleOriginId) {
    if (!channelApps.has(operationId)) {
      const message = world.spaces
        ?.flatMap((space) => space.channels)
        .flatMap((channel) => channel.messages)
        .find((each) => each.createOperationId === operationId);
      const bundle = message?.content.attachments?.find((file) => file.fileName.endsWith(".xdc"));
      channelApps.set(operationId, {
        instance: hexId(`webxdc:channel:${operationId}`).slice(0, 32),
        roomId,
        channelId,
        operationId,
        createdBy: message?.authorAccountId ?? localAccountId,
        context: "group",
        manifestName: "Shared checklist",
        iconHash: null,
        bundleHash: hexId("bundle:channel:checklist"),
        bundleOriginId: bundleOriginId ?? bundle?.originOperationId ?? hexId(`origin:${operationId}`),
        bundleFileName: "checklist.xdc",
        bundleBytes: 18_432,
        lastSerial: 3,
        lastSeenSerial: 3,
        summary: "3 of 5 done",
        needsNewer: false,
      });
    }
    return channelApps.get(operationId);
  }

  // S6: Tokyo's app room #chess-club: its pin (set by Aiko two days ago), or none.
  const appRoom = params.get("approom");
  let roomPin = appRoom === "empty" ? null : {
    name: "Chess",
    bundleHash: hexId("bundle:chess"),
    bundleBytes: 48_211,
    stateEpoch: 1,
    ledger: appRoom === "ledger",
    needsNewer: false,
    pinnedBy: accountId("aiko"),
    pinnedAtMs: Date.now() - 2 * 24 * 60 * 60 * 1000,
    instance: hexId("webxdc:room:chess").slice(0, 32),
    bundleOperationId: hexId("webxdc:room:bundle"),
    bundleOriginId: hexId("webxdc:room:origin"),
    bundleFileName: "chess.xdc",
    bundleMediaType: "application/zip",
    bundleCiphertextBytes: 48_299,
  };

  function roomInstance() {
    return roomPin === null || roomPin.instance === null ? undefined : {
      instance: roomPin.instance,
      roomId: spaceId("tokyo"),
      channelId: channelId("tokyo", TOKYO_APP_ROOM),
      operationId: roomPin.bundleOperationId,
      createdBy: roomPin.pinnedBy,
      context: "room",
      manifestName: roomPin.name,
      iconHash: null,
      bundleHash: roomPin.bundleHash,
      bundleOriginId: roomPin.bundleOriginId,
      bundleFileName: roomPin.bundleFileName,
      bundleBytes: roomPin.bundleBytes,
      lastSerial: 0,
      lastSeenSerial: 0,
      summary: null,
      needsNewer: false,
    };
  }

  function find(instance) {
    return instances.find((item) => item.instance === instance)
      ?? [...channelApps.values()].find((item) => item.instance === instance)
      ?? (roomInstance()?.instance === instance ? roomInstance() : undefined)
      ?? refuse("webxdc_instance_missing");
  }

  const commands = {
    webxdc_platform_status: () => status(),
    webxdc_status: () => status(),
    webxdc_instances: ({ peerAccountId }) => instances.filter((item) => item.peerAccountId === peerAccountId),
    webxdc_manifest: ({ request }) => manifestOf(find(request.instance).bundleFileName),
    webxdc_icon: () => null,
    webxdc_permissions: ({ request }) => permissionsOf(request.bundleHash),
    webxdc_permission_answer: ({ request }) => {
      if (request.bundleHash === hexId("bundle:events.xdc")) eventsPermission = request.allow ? "granted" : "denied";
      return permissionsOf(request.bundleHash);
    },
    yapp_notifications_setting: () => ({ enabled: notificationsEnabled }),
    yapp_reminders_ack: () => null,
    webxdc_set_theme: () => null,
    yapp_notifications_set_enabled: ({ request }) => {
      notificationsEnabled = request.enabled;
      return { enabled: notificationsEnabled };
    },
    webxdc_open: ({ request }) => {
      if (!available) refuse("webxdc_unavailable");
      if (engineCheck) {
        failureDetail = "the self-test page did not report in time";
        refuse("webxdc_engine_check_unfinished");
      }
      if (open !== null) refuse("webxdc_busy");
      const { x, y, width, height } = request;
      open = { instance: find(request.instance), rect: { x, y, width, height } };
      visible = true;
      drawView();
      if (realtime === "live" || realtime === "full" || realtime === "busy") {
        // Told again while the view is open: the pane may subscribe after the first.
        const instance = request.instance;
        const tell = () => {
          if (open?.instance.instance !== instance) return;
          emit?.("webxdc-realtime", {
            instance,
            live: realtime === "live",
            refused: realtime === "live" ? null : realtime,
          });
          window.setTimeout(tell, 300);
        };
        window.setTimeout(tell, 50);
      }
      return status();
    },
    webxdc_close: () => {
      open = null;
      drawView();
      return status();
    },
    webxdc_reclaim: ({ instance }) => {
      if (open?.instance.instance !== instance) return status();
      open = null;
      drawView();
      return status();
    },
    webxdc_set_visible: ({ visible: next }) => {
      if (open === null) refuse("webxdc_not_open");
      visible = next;
      drawView();
      return status();
    },
    webxdc_set_bounds: ({ request }) => {
      if (open === null) refuse("webxdc_not_open");
      open.rect = { x: request.x, y: request.y, width: request.width, height: request.height };
      drawView();
      return status();
    },
    webxdc_remove_instance: ({ instance }) => {
      find(instance);
      if (open?.instance.instance === instance) commands.webxdc_close();
      instances = instances.filter((item) => item.instance !== instance);
      for (const [operationId, app] of channelApps) if (app?.instance === instance) channelApps.set(operationId, null);
      return null;
    },
    webxdc_channel_instance: ({ request }) => (channelApps.has(request.operationId)
      ? channelApps.get(request.operationId)
      : channelApp(request)),
    webxdc_send_channel_instance: (args) => {
      const { request } = decodeBinaryArgs(args);
      const operationId = hexId(`webxdc:channel-sent:${channelApps.size}`);
      channelApp({ roomId: request.roomId, channelId: request.channelId, operationId });
      return { messageId: hexId(`message:${operationId}`), operationId };
    },
    webxdc_app_room: ({ request }) => {
      if (request.channelId !== channelId("tokyo", TOKYO_APP_ROOM)) return { canInstall: false, pin: null };
      return { canInstall: appRoom !== "member", pin: roomPin === null ? null : { ...roomPin } };
    },
    webxdc_set_channel_app: (args) => {
      const { request } = decodeBinaryArgs(args);
      if (roomPin?.ledger === true && request.resetState) refuse("scoped_rejected");
      const name = request.fileName.replace(/\.xdc$/iu, "");
      roomPin = {
        ...(roomPin ?? {}),
        name,
        bundleHash: hexId(`bundle:${name}:${Date.now()}`),
        bundleBytes: request.bundle.length,
        stateEpoch: (roomPin?.stateEpoch ?? 0) + (request.resetState || roomPin === null ? 1 : 0),
        ledger: request.ledger,
        pinnedBy: localAccountId,
        pinnedAtMs: Date.now(),
        instance: hexId(`webxdc:room:${name}`).slice(0, 32),
        bundleOperationId: hexId(`webxdc:room:bundle:${name}`),
        bundleOriginId: hexId(`webxdc:room:origin:${name}`),
        bundleFileName: request.fileName,
        bundleMediaType: "application/zip",
        bundleCiphertextBytes: request.bundle.length + 88,
      };
      return hexId(`webxdc:room:pin:${Date.now()}`);
    },
    webxdc_send_instance: (args) => {
      decodeBinaryArgs(args);
      const instance = hexId(`webxdc:sent:${instances.length}`).slice(0, 32);
      return { instance, deliveryId: hexId(`delivery:sent:${instance}`).slice(0, 32), packetId: hexId(`packet:${instance}`) };
    },
    // ADR 0069: the preview's stand-in bundles declare no setup fields.
    webxdc_bundle_setup: (args) => {
      decodeBinaryArgs(args);
      return [];
    },
    webxdc_catalog_fetch: async ({ request }) => {
      if (!ipConfirmed && request.acknowledgeIp !== true) refuse("webxdc_catalog_privacy_required");
      ipConfirmed = true;
      await new Promise((resolve) => window.setTimeout(resolve, 400));
      return structuredClone(CATALOG);
    },
    // The "Your Yapps" history and the picker's Recent tab: Kenji's DM Yapps, newest first, then one
    // in Tokyo's #general. One page; no live updates.
    my_yapp_sessions: () => {
      const tokyo = world.spaces?.find((space) => space.spaceId === spaceId("tokyo"));
      const dm = [...instances].reverse().map((item, index) => ({
        instance: item.instance,
        manifestName: item.manifestName,
        iconHash: null,
        createdBy: item.createdBy,
        place: { kind: "dm", peerAccountId: item.peerAccountId },
        messageId: item.deliveryId,
        lastActivityMs: Date.now() - (index + 1) * 47 * 60_000,
        isHost: item.createdBy === localAccountId,
        hasUnseen: index === 0,
        needsNewer: false,
      }));
      const channel = tokyo === undefined ? [] : [{
        instance: hexId("webxdc:recent-tokyo").slice(0, 32),
        manifestName: "Checklist",
        iconHash: null,
        createdBy: localAccountId,
        place: { kind: "channel", roomId: tokyo.spaceId, channelId: channelId("tokyo", "general"),
          spaceName: tokyo.name, channelName: "general", appRoom: false },
        messageId: null,
        lastActivityMs: Date.now() - 26 * 3_600_000,
        isHost: false,
        hasUnseen: false,
        needsNewer: false,
      }];
      return { sessions: [...dm, ...channel], next: null };
    },
    my_yapps_list: () => ({ official: OFFICIAL_YAPPS.map((yapp) => ({ ...yapp })), yapps: myYapps.map((yapp) => structuredClone(yapp)) }),
    my_yapps_add_file: (args) => {
      const { request } = decodeBinaryArgs(args);
      return keepYapp(request.fileName.replace(/\.xdc$/iu, ""), request.fileName, request.bundle.length, null, { kind: "file" });
    },
    my_yapps_add_catalog: async ({ request }) => {
      const app = CATALOG.apps.find((item) => item.id === request.appId) ?? refuse("webxdc_catalog_unknown_app");
      if (!app.supported) refuse("webxdc_catalog_needs_newer_app");
      await new Promise((resolve) => window.setTimeout(resolve, 600));
      return keepYapp(app.name.en, `${app.id}.xdc`, app.size, app.version, { kind: "catalog", appId: app.id });
    },
    my_yapps_link_preview: async ({ request }) => {
      if (!ipConfirmed && request.acknowledgeIp !== true) refuse("webxdc_catalog_privacy_required");
      ipConfirmed = true;
      await new Promise((resolve) => window.setTimeout(resolve, 500));
      const name = request.src.split("/").pop().replace(/\.update\.json$|\.xdc$/u, "");
      pendingLink = { src: request.src, name };
      return {
        src: request.src, id: hexId(`yapp:${name}`), name: name.charAt(0).toUpperCase() + name.slice(1),
        description: "Play noughts and crosses with a friend, one move at a time.", author: "Yappers",
        version: request.src.endsWith(".update.json") ? "1.0.0" : null, size: 11_857, verified: request.src.endsWith(".update.json"),
      };
    },
    my_yapps_link_add: ({ request }) => {
      if (pendingLink?.src !== request.src) refuse("my_yapps_link_expired");
      const name = pendingLink.name;
      pendingLink = null;
      return keepYapp(name.charAt(0).toUpperCase() + name.slice(1), `${name}.xdc`, 11_857, "1.0.0", { kind: "link", src: request.src });
    },
    my_yapps_update: ({ request }) => {
      const yapp = myYapps.find((item) => item.id === request.id) ?? refuse("my_yapps_missing");
      if (yapp.source.kind === "file") refuse("my_yapps_no_source");
      return { updated: false, yapp: structuredClone(yapp) };
    },
    my_yapps_remove: ({ request }) => {
      const before = myYapps.length;
      myYapps = myYapps.filter((item) => item.id !== request.id);
      return myYapps.length !== before;
    },
    my_yapps_bundle: ({ request }) => {
      OFFICIAL_YAPPS.find((item) => item.id === request.id) ?? myYapps.find((item) => item.id === request.id) ?? refuse("my_yapps_missing");
      return Uint8Array.of(80, 75, 5, 6).buffer;
    },
  };

  return {
    handles: (command) => Object.hasOwn(commands, command),
    invoke: (command, args) => commands[command](args ?? {}),
  };
}

