// Mocks the app password and the app lock (test round 1, T30): the five commands of
// `src/bridge/appLockBridge.ts` (`app_password_status`, `app_password_set`, `app_password_remove`,
// `app_unlock`, `app_lock`) and the `app-lock-changed` event, over one device's state that the
// commands really change. It keeps the real backend's rules that the UI shows: a password set,
// changed or removed needs the app unlocked, changing or removing it needs the current one, a
// wrong entry backs the next off (250 ms, doubling, at most five minutes) and the status names
// when, the status's `seq` grows with every change the event announces, and a wrong entry
// changes no `seq` and sends no event.
//
// Stand-alone like `pairing-backend.mjs`: a device's lock is not Space state, and it must work
// before any account (and so any scoped context) exists. The URL picks where the device starts:
//
//   ?lock=set      a password is set (`PREVIEW_APP_PASSWORD`) and the app is unlocked
//   ?lock=locked   ... and the app is locked, the keys open
//   ?lock=sealed   ... and the app just started: the keys are sealed (the startup prompt)
//   (none)         no password: the app works as it always did
//
// `&failures=N` starts with N wrong entries behind it, so the next wrong one waits 250 ms x 2^N.

/** The password of a preview device that starts with one. */
export const PREVIEW_APP_PASSWORD = "hub-preview";

const COMMANDS = [
  "app_password_status",
  "app_password_set",
  "app_password_remove",
  "app_unlock",
  "app_lock",
  "lock_indicators",
];

/** The content-free counts the lock screen may show (#171). */
export function readLockIndicators(search) {
  const params = new URLSearchParams(search);
  const count = (name) => {
    const value = Number.parseInt(params.get(name) ?? "0", 10);
    return Number.isSafeInteger(value) && value > 0 ? Math.min(value, 999) : 0;
  };
  return {
    mirroredSpaces: count("mirrors"),
    heldBackups: count("backups"),
    privateMode: params.get("private") === "1",
  };
}

const FIRST_FAILURE_DELAY_MS = 250;
const MAX_FAILURE_DELAY_MS = 300_000;
const MAX_PASSWORD_BYTES = 1024;
/** The key derivation takes a moment in the real backend; so does the mock, so a busy button shows. */
export const KDF_MS = 350;

/** A refusal as a command rejects: `{ code }`, with `retryAtMs` when it names a wait. */
export function refuse(code, retryAtMs) {
  throw retryAtMs === undefined ? { code } : { code, retryAtMs };
}

/** Where the URL says a device starts: `{ mode, failures }`. */
export function readLockParams(search) {
  const params = new URLSearchParams(search);
  const mode = params.get("lock");
  const failures = Number.parseInt(params.get("failures") ?? "0", 10);
  return {
    mode: mode === "set" || mode === "locked" || mode === "sealed" ? mode : "none",
    failures: Number.isSafeInteger(failures) && failures > 0 ? Math.min(failures, 31) : 0,
    indicators: readLockIndicators(search),
  };
}

/**
 * `emit(event, payload)` sends a Tauri event to the page; `pause(ms)` waits (the KDF), `now()`
 * reads the clock.
 */
export function createAppLockBackend({
  emit,
  params = { mode: "none", failures: 0 },
  pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  now = () => Date.now(),
}) {
  const started = params.mode;
  const indicators = params.indicators ?? {
    mirroredSpaces: 0,
    heldBackups: 0,
    privateMode: false,
  };
  const device = {
    password: started === "none" ? null : PREVIEW_APP_PASSWORD,
    locked: started === "locked" || started === "sealed",
    keysSealed: started === "sealed",
    failures: params.failures,
    retryAtMs: null,
    seq: 0,
  };
  if (device.failures > 0 && device.password !== null) {
    device.retryAtMs = now() + failureDelay(device.failures);
  }

  function failureDelay(failures) {
    return Math.min(FIRST_FAILURE_DELAY_MS * 2 ** Math.min(failures - 1, 31), MAX_FAILURE_DELAY_MS);
  }

  function status() {
    const passwordSet = device.password !== null;
    return {
      passwordSet,
      locked: passwordSet && (device.keysSealed || device.locked),
      keysSealed: passwordSet && device.keysSealed,
      retryAtMs: passwordSet ? device.retryAtMs : null,
      seq: device.seq,
    };
  }

  /** A change the event announces. */
  function changed() {
    device.seq += 1;
    const next = status();
    emit("app-lock-changed", next);
    return next;
  }

  function checkPassword(value) {
    if (typeof value !== "string" || value.length === 0) refuse("app_password_empty");
    if (new TextEncoder().encode(value).byteLength > MAX_PASSWORD_BYTES) {
      refuse("app_password_too_long");
    }
  }

  /** The current password was entered: it backs off after a wrong one, and forgets failures after a right one. */
  function checkCurrent(value) {
    checkPassword(value);
    if (device.retryAtMs !== null && now() < device.retryAtMs) {
      refuse("app_password_throttled", device.retryAtMs);
    }
    if (value !== device.password) {
      device.failures += 1;
      device.retryAtMs = now() + failureDelay(device.failures);
      refuse("app_password_wrong", device.retryAtMs);
    }
    device.failures = 0;
    device.retryAtMs = null;
  }

  function unlocked() {
    if (status().locked) refuse("app_locked");
  }

  const commands = {
    app_password_status: () => status(),

    lock_indicators: () => indicators,

    async app_password_set({ currentPassword = null, newPassword }) {
      checkPassword(newPassword);
      unlocked();
      if (device.password !== null) {
        if (currentPassword === null) refuse("app_password_current_required");
        checkCurrent(currentPassword);
      }
      await pause(KDF_MS);
      device.password = newPassword;
      device.locked = false;
      return changed();
    },

    async app_password_remove({ currentPassword }) {
      checkPassword(currentPassword);
      unlocked();
      if (device.password === null) refuse("app_password_not_set");
      checkCurrent(currentPassword);
      await pause(KDF_MS);
      device.password = null;
      device.locked = false;
      device.keysSealed = false;
      return changed();
    },

    async app_unlock({ password }) {
      checkPassword(password);
      if (device.password === null) refuse("app_password_not_set");
      await pause(KDF_MS);
      checkCurrent(password);
      device.locked = false;
      device.keysSealed = false;
      return changed();
    },

    app_lock() {
      if (device.password === null) refuse("app_password_not_set");
      device.locked = true;
      return changed();
    },
  };

  return {
    handles: (command) => COMMANDS.includes(command),
    async invoke(command, args) {
      return structuredClone(await commands[command](args ?? {}));
    },
    /**
     * What the deadhand mock (`deadhand-backend.mjs`, test round 1, T44) asks of the lock: whether a
     * password is set, when a backoff ends, and the check a command that needs the current password
     * makes -- the app unlocked (unless `requireUnlocked` is false: the panic prompt works locked
     * too), then the password, which backs the next entry off when wrong.
     */
    passwordSet: () => device.password !== null,
    throttledUntil: () =>
      device.retryAtMs !== null && now() < device.retryAtMs ? device.retryAtMs : null,
    check(password, { requireUnlocked = true } = {}) {
      checkPassword(password);
      if (requireUnlocked) unlocked();
      if (device.password === null) refuse("app_password_not_set");
      checkCurrent(password);
    },
    /** What a second window or a script does to this device: locks it, unlocks it, drops its password. */
    outside: {
      lock: () => commands.app_lock(),
      unlock() {
        device.locked = false;
        device.keysSealed = false;
        return changed();
      },
      removePassword() {
        device.password = null;
        device.locked = false;
        device.keysSealed = false;
        return changed();
      },
    },
  };
}
