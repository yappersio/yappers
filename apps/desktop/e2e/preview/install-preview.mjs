// Installs the preview's mocked Tauri backend in the page, before the app
// mounts (`src/dev/previewBackend.ts`, dev-only): the shared mock
// (`installTauriMock`) for the account, friends, activity and settings
// commands, falling through to the scoped backend for everything it does not
// know; per-friend direct messages in front of it; the scenario's read delay;
// a clock anchored at the fixtures' base time so every screenshot shows the
// same times; and the ticker that moves the voice speaking set on.

import { installTauriMock } from "../product-shell-mock.mjs";
import { createDirectMessageBackend } from "./dm-backend.mjs";
import { BASE_TIME_MS } from "./ids.mjs";
import { buildPreviewWorld } from "./scenarios.mjs";
import { createScopedBackend } from "./scoped-backend.mjs";

/** How often the speaking set moves on: well under the backend's ten times a second. */
const SPEAKING_TICK_MS = 650;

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
 * scenario's read delay; `liveClock` keeps the real clock. Answers the route
 * the scenario opens when the URL names none.
 */
export function installPreviewBackend({ scenario, delayMs, liveClock }) {
  if (!liveClock) anchorClock(BASE_TIME_MS);
  const world = buildPreviewWorld(scenario, delayMs === null ? {} : { delayMs });
  let host = null;
  let scoped = null;
  installTauriMock({
    snapshot: world.snapshot,
    activity: world.activity,
    providerActivity: world.providerActivity,
    activityPages: [],
    conversationPages: [],
    settings: world.contentSettings,
    handoffMode: world.handoffMode,
    holdSnapshot: world.holdSnapshot,
    createFallback(mockHost) {
      host = {
        ...mockHost,
        schedule: (callback, delay) => window.setTimeout(callback, delay),
      };
      scoped = createScopedBackend(world, host);
      return (command, args) => scoped.invoke(command, args);
    },
  });

  const directMessages = createDirectMessageBackend(world, host);
  const internals = window.__TAURI_INTERNALS__;
  const mockInvoke = internals.invoke;
  internals.invoke = async (command, args = {}) => {
    if (world.delayMs > 0 && !isInstant(command)) {
      await new Promise((resolve) => window.setTimeout(resolve, world.delayMs));
    }
    return directMessages.handles(command)
      ? directMessages.invoke(command, args)
      : mockInvoke(command, args);
  };
  window.setInterval(() => scoped.tick(), SPEAKING_TICK_MS);
  // For poking at the preview from the devtools console.
  window.__HUB_PREVIEW__ = { scenario, backend: scoped };
  return { defaultRoute: world.defaultRoute };
}
