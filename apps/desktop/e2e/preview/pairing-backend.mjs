// Mocks the joiner side of device pairing (`start_device_pairing`,
// `resume_device_pairing`, `cancel_device_pairing`): the account bridge
// commands this device calls while linking to an existing account instead
// of creating or importing one (bridge/backend.ts's `JoinerPairingSnapshot`).
// A real pairing needs a second device, which the preview never has, so
// fixtures/pairing.mjs's named scripts play every state that type can be
// in, one call at a time -- nothing advances on its own, unlike the scoped
// backend's scheduled effects. `start_device_pairing` begins the script
// `setNextPairingScript` last named (`"default"` otherwise) at its first
// step; `resume_device_pairing` steps to the next one, holding at the last;
// `cancel_device_pairing` shows "cancelling" once, then returns to the
// entry screen (`pairing: null`) on a second call.
//
// This stays a stand-alone module rather than a `createScopedBackend`
// command: pairing mutates the top-level account snapshot the way
// `create_account` and `import_account` do, not Space state, and it must
// keep working before any account (and so any scoped context) exists.

import { hexId } from "./ids.mjs";
import { CODE_LIFETIME_MS, PAIRING_CODE, PAIRING_SHORT_CODE, PAIRING_SCRIPT_NAMES, PAIRING_SCRIPTS, pairedAccount } from "./fixtures/pairing.mjs";

export { PAIRING_SCRIPT_NAMES };

/** `step`'s `JoinerPairingSnapshot` fields (minus `session_id`), or `null` for the synthetic `"ready"` step. */
function stepFields(step, startedAtMs) {
  switch (step.state) {
    case "waiting":
      return {
        state: "waiting",
        pairing_code: PAIRING_CODE,
        short_code: PAIRING_SHORT_CODE,
        replaced_previous_session: false,
        expires_at_ms: step.expired === true ? startedAtMs - 60_000 : startedAtMs + CODE_LIFETIME_MS,
      };
    case "comparing":
      return {
        state: "comparing",
        words: step.words,
        approver_account_id: step.approverAccountId,
        approver_display_name: step.approverDisplayName ?? null,
        expires_at_ms: startedAtMs + CODE_LIFETIME_MS,
        confirmed: step.confirmed === true,
      };
    case "connecting":
    case "catching_up":
    case "installing":
      return { state: step.state };
    case "recovery":
      return { state: "recovery", history_unavailable: step.historyUnavailable, bootstrap_pending: false, reason: step.reason };
    case "discard_required":
      return { state: "discard_required", discard_started: step.discardStarted, reason: step.reason };
    case "failed":
      return { state: "failed", reason: step.reason };
    default:
      return null; // "ready"
  }
}

function refuse(code) {
  throw { code };
}

export function createPairingBackend() {
  let session = null; // { id, script, index, startedAtMs, cancelling }
  let nextScript = "default";
  let ordinal = 0;
  let revision = 1;

  const UNINITIALIZED_BACKEND = "waiting_for_account";
  const READY_BACKEND = "ready";

  function snapshotFor(account, backendState) {
    revision += 1;
    return {
      revision,
      backend: {
        storeOpen: true,
        schemaVersion: 20,
        supportedSchemaVersion: 20,
        contentStorageDegraded: false,
        network: { state: backendState },
      },
      account,
    };
  }

  function view() {
    const script = PAIRING_SCRIPTS[session.script];
    const fields = stepFields(script[session.index], session.startedAtMs);
    if (fields === null) {
      const account = pairedAccount();
      session = null;
      return snapshotFor(account, READY_BACKEND);
    }
    return snapshotFor(
      { state: "uninitialized", pairing: { session_id: session.id, ...fields } },
      UNINITIALIZED_BACKEND,
    );
  }

  function requireSession(sessionId) {
    if (session === null || session.id !== sessionId) refuse("pairing_session_not_found");
  }

  const commands = {
    start_device_pairing() {
      ordinal += 1;
      session = {
        id: hexId(`pairing:session:${ordinal}`),
        script: nextScript,
        index: 0,
        startedAtMs: Date.now(),
      };
      nextScript = "default";
      return view();
    },
    start_device_pairing_from_code() {
      ordinal += 1;
      session = {
        id: hexId(`pairing:session:${ordinal}`),
        script: "connecting",
        index: 0,
        startedAtMs: Date.now(),
      };
      return view();
    },
    resume_device_pairing(args) {
      requireSession(args.sessionId);
      const script = PAIRING_SCRIPTS[session.script];
      session.index = Math.min(session.index + 1, script.length - 1);
      return view();
    },
    answer_pairing_words(args) {
      if (session === null || session.id !== args.sessionId) refuse("pairing_not_active");
      const step = PAIRING_SCRIPTS[session.script][session.index];
      if (step.state !== "comparing") refuse("pairing_not_active");
      step.confirmed = args.matches === true;
      return view();
    },
    cancel_device_pairing(args) {
      requireSession(args.sessionId);
      if (session.cancelling === true) {
        session = null;
        return snapshotFor({ state: "uninitialized", pairing: null }, UNINITIALIZED_BACKEND);
      }
      session.cancelling = true;
      return snapshotFor(
        { state: "uninitialized", pairing: { session_id: args.sessionId, state: "cancelling" } },
        UNINITIALIZED_BACKEND,
      );
    },
  };

  return {
    handles(command) {
      // The approver's words have no joiner session here: let the shared mock answer them.
      if (command === "answer_pairing_words" && session === null) return false;
      return Object.hasOwn(commands, command);
    },
    async invoke(command, args) {
      return structuredClone(commands[command](args ?? {}));
    },
    /** Which script the next `start_device_pairing` plays; lets a preview scenario reach a named pairing state. */
    setNextPairingScript(name) {
      if (!Object.hasOwn(PAIRING_SCRIPTS, name)) throw new Error(`unknown pairing script ${name}`);
      nextScript = name;
    },
  };
}
