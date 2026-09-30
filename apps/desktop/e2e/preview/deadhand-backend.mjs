// Mocks the deadhand (test round 1, T44): the five commands of `src/bridge/deadhandBridge.ts`
// (`deadhand_status`, `deadhand_set_panic`, `deadhand_set_duress`, `deadhand_set_inactivity`,
// `deadhand_panic`) and the `deadhand-changed` event, over one device's state that the commands
// really change, on top of the app lock mock (`app-lock-backend.mjs`). It keeps the real backend's
// rules that the UI shows: every trigger needs an app password (`available`), a change needs the app
// unlocked and the password (a wrong one backs the next off, as an unlock's does), turning one on
// needs a recovery proof (three words of the phrase at distinct positions, or another device), the
// duress password cannot be the app password, the panic prompt works locked too and refuses while
// the panic trigger is off, and the duress password wipes at `app_unlock` instead of unlocking. A
// wipe never answers: the page is hidden and the promise stays pending, as the window hides and the
// process restarts. Removing the app password turns every trigger off first. The status's `seq`
// grows with every change the event announces.
//
// It also answers the global-shortcut plugin's `register` and `unregister` (keeping the handler, so
// `press(accelerator)` plays a key press; a `?shortcut=busy` device refuses every registration, as
// another app holding the key would) and `summon_main_window`. The URL picks where the device
// starts, on top of `?lock=`:
//
//   ?deadhand=panic,duress,inactivity   these triggers are on (needs `?lock=set` or another password)
//   ?words=none                         this device holds no recovery words (only "another device")
//   ?otherDevice=none                   the account has no other device
//   ?shortcut=busy                      the system refuses every shortcut

import { KDF_MS, refuse } from "./app-lock-backend.mjs";

/** The recovery phrase of a preview device that holds one. */
export const PREVIEW_RECOVERY_PHRASE = [
  "abandon",
  "ability",
  "able",
  "about",
  "above",
  "absent",
  "absorb",
  "abstract",
  "absurd",
  "abuse",
  "access",
  "accident",
];

/** What a preview device with the panic trigger on holds, and its duress password. */
export const PREVIEW_PANIC_SHORTCUT = "Control+Alt+KeyP";
export const PREVIEW_DURESS_PASSWORD = "duress-preview";

const DAY_MS = 24 * 60 * 60 * 1_000;
const INACTIVITY_DAYS = [3, 7, 14, 30, 90];
const MODIFIERS = ["Control", "Alt", "Shift", "Super"];
const COMMANDS = [
  "deadhand_status",
  "deadhand_set_panic",
  "deadhand_set_duress",
  "deadhand_set_inactivity",
  "deadhand_panic",
  // The app lock's commands the deadhand changes the meaning of.
  "app_unlock",
  "app_password_set",
  "app_password_remove",
  // The system: the panic shortcut's registration and the window's coming back.
  "plugin:global-shortcut|register",
  "plugin:global-shortcut|unregister",
  "summon_main_window",
];

/** Where the URL says a device starts. */
export function readDeadhandParams(search) {
  const params = new URLSearchParams(search);
  const armed = new Set((params.get("deadhand") ?? "").split(",").filter(Boolean));
  return {
    panic: armed.has("panic"),
    duress: armed.has("duress"),
    inactivity: armed.has("inactivity"),
    words: params.get("words") !== "none",
    otherDevice: params.get("otherDevice") !== "none",
    shortcutBusy: params.get("shortcut") === "busy",
  };
}

const NO_PARAMS = readDeadhandParams("");

function isPanicShortcut(value) {
  if (typeof value !== "string" || value.length > 64) return false;
  const parts = value.split("+");
  const key = parts.pop() ?? "";
  return (
    key.length > 0 &&
    key.length <= 24 &&
    /^[A-Za-z0-9]+$/u.test(key) &&
    !MODIFIERS.includes(key) &&
    parts.length > 0 &&
    parts.every((part) => MODIFIERS.includes(part)) &&
    new Set(parts).size === parts.length
  );
}

/**
 * `emit(event, payload)` sends a Tauri event to the page; `appLock` is the app lock mock;
 * `onWipe()` is what the page does when a wipe happens (hides itself); `pause(ms)` waits (the key
 * derivation), `now()` reads the clock.
 */
export function createDeadhandBackend({
  emit,
  appLock,
  params = NO_PARAMS,
  onWipe = () => undefined,
  pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  now = () => Date.now(),
}) {
  const device = {
    panicShortcut: params.panic ? PREVIEW_PANIC_SHORTCUT : null,
    duress: params.duress ? PREVIEW_DURESS_PASSWORD : null,
    inactivityDays: params.inactivity ? 30 : null,
    lastUnlockedAtMs: now(),
    words: params.words,
    otherDevice: params.otherDevice,
    seq: 0,
    wiping: false,
  };
  /** The handlers the page registered with the global-shortcut plugin, by accelerator. */
  const registered = new Map();
  const summons = [];

  function status() {
    const available = appLock.passwordSet();
    const timer = available ? device.inactivityDays : null;
    return {
      available,
      panicShortcut: available ? device.panicShortcut : null,
      duressSet: available && device.duress !== null,
      inactivityDays: timer,
      lastUnlockedAtMs: timer === null ? null : device.lastUnlockedAtMs,
      wipeDueAtMs: timer === null ? null : device.lastUnlockedAtMs + timer * DAY_MS,
      recoveryWordsAvailable: device.words,
      seq: device.seq,
    };
  }

  /** A change the event announces. */
  function changed() {
    device.seq += 1;
    const next = status();
    emit("deadhand-changed", next);
    return next;
  }

  /** A wipe: the page goes, the promise never answers. */
  function wipe() {
    device.wiping = true;
    onWipe();
    return new Promise(() => undefined);
  }

  function notWiping() {
    if (device.wiping) refuse("deadhand_wiping");
  }

  /** The proof turning a trigger on carries. */
  function checkProof(proof) {
    if (proof === null || proof === undefined) refuse("deadhand_recovery_proof_required");
    if (proof.kind === "otherDevice") {
      if (!device.otherDevice) refuse("deadhand_no_other_device");
      return;
    }
    const positions = proof.positions ?? [];
    if (new Set(positions).size !== positions.length) refuse("deadhand_recovery_words_wrong");
    if (!device.words) refuse("deadhand_recovery_words_unavailable");
    const matches = positions.every(
      (position, index) =>
        PREVIEW_RECOVERY_PHRASE[position]?.toLowerCase() ===
        String(proof.words?.[index] ?? "").trim().toLowerCase(),
    );
    if (!matches) refuse("deadhand_recovery_words_wrong");
  }

  /**
   * Every change: the app unlocked and not wiping, the password (a wrong one backs off), the proof
   * when a trigger goes from off to on. The change itself runs once all that held, and counts as an
   * unlock for the inactivity timer.
   */
  async function change({ password, proof, enabling, verify = () => undefined, apply }) {
    notWiping();
    appLock.check(password);
    await pause(KDF_MS);
    verify();
    if (enabling()) checkProof(proof);
    apply();
    device.lastUnlockedAtMs = now();
    return changed();
  }

  const commands = {
    deadhand_status: () => status(),

    async deadhand_set_panic({ password, shortcut = null, proof = null }) {
      if (shortcut !== null && !isPanicShortcut(shortcut)) refuse("deadhand_shortcut_invalid");
      return change({
        password,
        proof,
        enabling: () => device.panicShortcut === null && shortcut !== null,
        apply: () => {
          device.panicShortcut = shortcut;
        },
      });
    },

    async deadhand_set_duress({ password, duressPassword = null, proof = null }) {
      if (duressPassword !== null && (typeof duressPassword !== "string" || duressPassword === "")) {
        refuse("app_password_empty");
      }
      return change({
        password,
        proof,
        enabling: () => device.duress === null && duressPassword !== null,
        // The app password itself is refused as a duress password.
        verify: () => {
          if (duressPassword !== null && duressPassword === password) {
            refuse("deadhand_duress_same_as_password");
          }
        },
        apply: () => {
          device.duress = duressPassword;
        },
      });
    },

    async deadhand_set_inactivity({ password, days = null, proof = null }) {
      if (days !== null && !INACTIVITY_DAYS.includes(days)) refuse("deadhand_period_invalid");
      return change({
        password,
        proof,
        enabling: () => device.inactivityDays === null && days !== null,
        apply: () => {
          device.inactivityDays = days;
        },
      });
    },

    /** The panic prompt: the right password (or the duress one) wipes; a wrong one is refused. */
    async deadhand_panic({ password }) {
      notWiping();
      if (device.panicShortcut === null) refuse("deadhand_panic_off");
      await pause(KDF_MS);
      if (device.duress !== null && password === device.duress && appLock.throttledUntil() === null) {
        return wipe();
      }
      appLock.check(password, { requireUnlocked: false });
      return wipe();
    },

    /** The duress password wipes at the unlock prompt; every other entry is the app lock's. */
    async app_unlock(args) {
      if (
        device.duress !== null &&
        args.password === device.duress &&
        appLock.throttledUntil() === null
      ) {
        await pause(KDF_MS);
        return wipe();
      }
      return appLock.invoke("app_unlock", args);
    },

    /** A password set makes the triggers available; the deadhand announces it as its own change. */
    async app_password_set(args) {
      const locked = await appLock.invoke("app_password_set", args);
      changed();
      return locked;
    },

    /** Removing the password turns every trigger off first. */
    async app_password_remove(args) {
      const locked = await appLock.invoke("app_password_remove", args);
      device.panicShortcut = null;
      device.duress = null;
      device.inactivityDays = null;
      changed();
      return locked;
    },

    "plugin:global-shortcut|register"({ shortcuts, handler }) {
      if (params.shortcutBusy) throw "shortcut is already registered by another application";
      for (const shortcut of shortcuts) registered.set(shortcut, handler);
      return null;
    },

    "plugin:global-shortcut|unregister"({ shortcuts }) {
      for (const shortcut of shortcuts) registered.delete(shortcut);
      return null;
    },

    summon_main_window() {
      summons.push(now());
      return null;
    },
  };

  return {
    handles: (command) => COMMANDS.includes(command),
    async invoke(command, args) {
      return structuredClone(await commands[command](args ?? {}));
    },
    /** What the page registered with the global-shortcut plugin, as accelerators. */
    registered: () => [...registered.keys()],
    /** Plays a press of a registered shortcut; whether one was registered. */
    press(accelerator) {
      const handler = registered.get(accelerator);
      if (handler === undefined) return false;
      handler.onmessage({ shortcut: accelerator, id: 1, state: "Pressed" });
      return true;
    },
    /** How often the window was asked to come back. */
    summons: () => summons.length,
    /** What a second window or a script does to this device. */
    outside: {
      turnOff() {
        device.panicShortcut = null;
        device.duress = null;
        device.inactivityDays = null;
        return changed();
      },
    },
    wiped: () => device.wiping,
  };
}
