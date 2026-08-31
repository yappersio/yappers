import assert from "node:assert/strict";
import { createHmac, randomBytes } from "node:crypto";

const TOKEN = /^[0-9a-f]{16}$/u;
const COUNT = new Set([0, 1, 2]);
const SOURCE = new Set(["product", "harness_oracle"]);

/**
 * Retains only redacted correlation facts. All observer inputs are transient.
 * Callers must record Command Lens cleanup even when opening/querying failed.
 */
export function createFlow0ProductCanonicalCorrelation({
  runSecret = randomBytes(32),
  registerSecret = () => {},
} = {}) {
  let secret = Buffer.from(runSecret);
  assert.equal(secret.length, 32, "product-canonical run secret must be 32 bytes");
  assert.equal(typeof registerSecret, "function", "product-canonical secret registrar is required");
  registerSecret(secret.toString("hex"));

  let lifecycle = "new";
  let raw = null;
  let values = null;
  let firstRelevantRevision = null;
  let postEventProductSnapshotRecorded = false;
  let exactOracleSnapshotRecorded = false;
  let stableSessionObserved = false;
  let sessionConflict = false;

  function reset() {
    assert.equal(lifecycle, "new", "product-canonical correlation resets exactly once");
    lifecycle = "reset";
  }

  function begin({ ownerAccountId, peerAccountId, sessionId }) {
    assert.equal(lifecycle, "reset", "product-canonical correlation must reset before begin");
    assertNonEmptyString(ownerAccountId, "owner account id");
    assertNonEmptyString(peerAccountId, "peer account id");
    assertSessionId(sessionId, "session id");
    for (const value of [ownerAccountId, peerAccountId]) registerSecret(value);
    if (typeof sessionId === "string") registerSecret(sessionId);
    const attempt = randomBytes(16).toString("hex");
    registerSecret(attempt);
    raw = { ownerAccountId, peerAccountId, sessionId };
    values = {
      resetCount: 1,
      sealed: false,
      duplicateObserved: false,
      attemptToken: token("attempt", attempt),
      ownerToken: token("owner", ownerAccountId),
      peerToken: token("peer", peerAccountId),
      event: {
        relevantCount: 0,
        accountMatched: false,
        sessionStable: false,
        fullObserved: false,
        accountScopeObserved: false,
        revisionToken: null,
      },
      productSnapshot: {
        completedCount: 0,
        afterRelevantEvent: false,
        accountMatched: false,
        revisionAtLeastEvent: false,
        revisionMatchesOracle: false,
        peerRowCount: 0,
        peerAccepted: false,
        profilePresent: false,
      },
      canonicalWitness: null,
      peopleState: null,
      frontendCanonicalSawAcceptedPeer: false,
    };
    lifecycle = "observing";
  }

  function recordEvent({ accountId, sessionId, full, accountScope, revision }) {
    assertObserving("event");
    assertNonEmptyString(accountId, "event account id");
    assertSessionId(sessionId, "event session id");
    assertBoolean(full, "event full");
    assertBoolean(accountScope, "event account scope");
    assertRevision(revision, "event revision");
    registerSecret(accountId);
    if (typeof sessionId === "string") registerSecret(sessionId);
    const accountMatched = accountId === raw.ownerAccountId;
    const sessionStable = accountMatched && sessionId === raw.sessionId;
    values.event.accountMatched ||= accountMatched;
    if (accountMatched && !sessionStable) {
      sessionConflict = true;
      firstRelevantRevision = null;
      values.event.relevantCount = 0;
      values.event.fullObserved = false;
      values.event.accountScopeObserved = false;
      values.event.revisionToken = null;
      values.productSnapshot.afterRelevantEvent = false;
      values.productSnapshot.accountMatched = false;
      values.productSnapshot.revisionAtLeastEvent = false;
      values.productSnapshot.revisionMatchesOracle = false;
      values.productSnapshot.peerRowCount = 0;
      values.productSnapshot.peerAccepted = false;
      values.productSnapshot.profilePresent = false;
      postEventProductSnapshotRecorded = false;
      exactOracleSnapshotRecorded = false;
    }
    stableSessionObserved ||= sessionStable;
    values.event.sessionStable = stableSessionObserved && !sessionConflict;
    if (!sessionStable || sessionConflict) return;
    values.event.fullObserved ||= full;
    values.event.accountScopeObserved ||= accountScope;
    if (!full && !accountScope) return;
    values.event.relevantCount = saturatingIncrement(values.event.relevantCount);
    if (firstRelevantRevision === null) {
      firstRelevantRevision = revision;
      values.event.revisionToken = token("revision", String(revision));
    }
  }

  function recordProductSnapshot({ source, accountId, revision, oracleRevision, contacts }) {
    assertObserving("product snapshot");
    assert.equal(SOURCE.has(source), true, "product snapshot source is invalid");
    if (source === "harness_oracle") return;
    assertNonEmptyString(accountId, "product snapshot account id");
    assertRevision(revision, "product snapshot revision");
    assertRevision(oracleRevision, "oracle revision");
    assert.ok(Array.isArray(contacts), "product snapshot contacts must be an array");
    registerSecret(accountId);
    registerContactSecrets(contacts, registerSecret);

    values.productSnapshot.completedCount = saturatingIncrement(
      values.productSnapshot.completedCount,
    );
    if (firstRelevantRevision === null || exactOracleSnapshotRecorded) return;
    const exactOracleRevision = revision === oracleRevision;
    if (postEventProductSnapshotRecorded && !exactOracleRevision) return;
    postEventProductSnapshotRecorded = true;
    exactOracleSnapshotRecorded = exactOracleRevision;
    const peers = contacts.filter((contact) => contact?.accountId === raw.peerAccountId);
    const peer = peers.length === 1 ? peers[0] : null;
    values.productSnapshot.afterRelevantEvent = true;
    values.productSnapshot.accountMatched = accountId === raw.ownerAccountId;
    values.productSnapshot.revisionAtLeastEvent =
      firstRelevantRevision !== null && revision >= firstRelevantRevision;
    values.productSnapshot.revisionMatchesOracle = revision === oracleRevision;
    values.productSnapshot.peerRowCount = saturatingCount(peers.length);
    values.productSnapshot.peerAccepted = peer?.state === "accepted";
    values.productSnapshot.profilePresent = isPlainObject(peer?.profile);
  }

  function recordCommandLens({
    commandOpened,
    query,
    options,
    queryCleared,
    commandClosed,
  }) {
    assertObserving("Command Lens");
    assert.equal(values.canonicalWitness, null, "product-canonical Command Lens is already recorded");
    assertBoolean(commandOpened, "Command Lens opened");
    assert.equal(typeof query, "string", "Command Lens query must be a string");
    assert.ok(Array.isArray(options), "Command Lens options must be an array");
    assertBoolean(queryCleared, "Command Lens query cleared");
    assertBoolean(commandClosed, "Command Lens closed");
    if (query.length > 0) registerSecret(query);
    for (const option of options) {
      assertPlainObject(option, "Command Lens option");
      assert.deepEqual(Object.keys(option), ["id", "title"]);
      assertNonEmptyString(option.id, "Command Lens option id");
      assertNonEmptyString(option.title, "Command Lens option title");
      registerSecret(option.id);
      registerSecret(option.title);
    }
    const personId = `person:${raw.peerAccountId}`;
    const messageId = `message:${raw.peerAccountId}`;
    const personOptions = options.filter((option) => option.id === personId);
    const messageOptions = options.filter((option) => option.id === messageId);
    const fallbackTitle = raw.peerAccountId.slice(0, 12);
    const exactOptions = [...personOptions, ...messageOptions];
    values.canonicalWitness = {
      commandOpened,
      fullPeerQueryEntered: query === raw.peerAccountId,
      exactPeopleOptionCount: saturatingCount(personOptions.length),
      exactMessageOptionCount: saturatingCount(messageOptions.length),
      fallbackTitleMatches:
        personOptions.length === 1 &&
        messageOptions.length === 1 &&
        exactOptions.every((option) => option.title === fallbackTitle),
      queryCleared,
      commandClosed,
    };
  }

  function recordPeopleState({ searchObserved, search, acceptedTabVisible, acceptedTabSelected }) {
    assertObserving("People state");
    assert.equal(values.peopleState, null, "product-canonical People state is already recorded");
    const observed = assertBoolean(searchObserved, "People search observed");
    assert.equal(typeof search, "string", "People search must be a string");
    if (search.length > 0) registerSecret(search);
    const visible = assertBoolean(acceptedTabVisible, "Accepted tab visible");
    const selected = assertBoolean(acceptedTabSelected, "Accepted tab selected");
    assert.equal(selected && !visible, false, "hidden Accepted tab cannot be selected");
    values.peopleState = {
      searchObserved: observed,
      searchEmpty: observed && search.length === 0,
      acceptedTabVisible: visible,
      acceptedTabSelected: selected,
    };
  }

  function seal() {
    assertObserving("seal");
    assert.notEqual(values.canonicalWitness, null, "product-canonical Command Lens is missing");
    assert.notEqual(values.peopleState, null, "product-canonical People state is missing");
    values.duplicateObserved = deriveDuplicateObserved(values);
    values.frontendCanonicalSawAcceptedPeer = deriveFrontendCanonicalSawAcceptedPeer(values);
    values.sealed = true;
    const output = sanitizeProductCanonicalCorrelation(values);
    secret.fill(0);
    lifecycle = "sealed";
    return output;
  }

  function clear() {
    assert.notEqual(lifecycle, "cleared", "product-canonical correlation is already cleared");
    secret.fill(0);
    raw = null;
    values = null;
    firstRelevantRevision = null;
    postEventProductSnapshotRecorded = false;
    exactOracleSnapshotRecorded = false;
    stableSessionObserved = false;
    sessionConflict = false;
    lifecycle = "cleared";
  }

  function token(domain, value) {
    assert.notEqual(lifecycle, "cleared", "product-canonical correlation is cleared");
    return createHmac("sha256", secret)
      .update("hub.flow0.product-canonical-correlation.v1\0", "utf8")
      .update(domain, "utf8")
      .update("\0", "utf8")
      .update(value, "utf8")
      .digest("hex")
      .slice(0, 16);
  }

  function assertObserving(next) {
    assert.equal(lifecycle, "observing", `product-canonical ${next} is out of order`);
  }

  return Object.freeze({
    reset,
    begin,
    recordEvent,
    recordProductSnapshot,
    recordCommandLens,
    recordPeopleState,
    seal,
    clear,
  });
}

/**
 * Install one read-only A2 WebView observer. `records` returned by take are
 * transient raw facts and must flow directly into the redacting correlation.
 */
export async function installFlow0ProductCanonicalObserver(page, { ownerAccountId, peerAccountId }) {
  assert.equal(typeof page?.evaluate, "function", "observer page is required");
  assertNonEmptyString(ownerAccountId, "observer owner account id");
  assertNonEmptyString(peerAccountId, "observer peer account id");
  await page.evaluate(
    async ({ ownerAccountId: expectedOwner, peerAccountId: expectedPeer }) => {
      const internals = window.__TAURI_INTERNALS__;
      if (
        typeof internals?.invoke !== "function" ||
        typeof internals?.transformCallback !== "function" ||
        typeof internals?.unregisterCallback !== "function"
      ) {
        throw new Error("Tauri event bridge is unavailable");
      }
      if (window.__hubFlow0ProductCanonicalObserver !== undefined) {
        throw new Error("product-canonical observer already installed");
      }

      const state = {
        originalInvoke: internals.invoke,
        observedInvoke: null,
        handlerId: null,
        eventId: null,
        invokeHarnessOracle: null,
        records: [],
        overflow: { events: false, productSnapshots: false },
        nextOrder: 0,
        pendingProductCalls: 0,
        pendingResolvers: [],
      };
      const append = (record, order = state.nextOrder++) => {
        if (state.records.length >= 32) {
          if (record.kind === "event") state.overflow.events = true;
          else state.overflow.productSnapshots = true;
          return;
        }
        state.records.push({ order, ...record });
      };
      const finishProductCall = () => {
        state.pendingProductCalls -= 1;
        if (state.pendingProductCalls === 0) {
          for (const resolve of state.pendingResolvers.splice(0)) resolve();
        }
      };
      state.awaitPendingProductCalls = () =>
        state.pendingProductCalls === 0
          ? Promise.resolve()
          : new Promise((resolve) => state.pendingResolvers.push(resolve));
      const safeInteger = (value) => Number.isSafeInteger(value) && value >= 0 ? value : null;
      const exactContacts = (value) => {
        const contacts = Array.isArray(value?.account?.contacts) ? value.account.contacts : [];
        const matching = [];
        for (const contact of contacts) {
          if (contact?.accountId !== expectedPeer || matching.length >= 2) continue;
          const profile =
            contact.profile !== null && typeof contact.profile === "object" && !Array.isArray(contact.profile)
              ? { displayName: typeof contact.profile.displayName === "string" ? contact.profile.displayName : null }
              : null;
          matching.push({
            accountId: contact.accountId,
            state: typeof contact.state === "string" ? contact.state : null,
            profile,
          });
        }
        return matching;
      };
      const captureEvent = (event) => {
        const payload = event?.payload;
        const scopes = Array.isArray(payload?.scopes) ? payload.scopes : [];
        append({
          kind: "event",
          accountId: typeof payload?.accountId === "string" ? payload.accountId : null,
          sessionId: safeInteger(payload?.sessionId),
          full: payload?.full === true,
          accountScope: scopes.some((scope) => scope?.kind === "account"),
          revision: safeInteger(payload?.revision),
        });
      };
      const captureSnapshot = (result, order) => {
        append({
          kind: "productSnapshot",
          source: "product",
          accountId: typeof result?.account?.accountId === "string" ? result.account.accountId : null,
          revision: safeInteger(result?.revision),
          contacts: exactContacts(result),
        }, order);
      };

      state.handlerId = internals.transformCallback(captureEvent);
      const observedInvoke = async function (command, args, options) {
        const invokeArgs = arguments;
        if (command !== "get_app_snapshot") {
          return state.originalInvoke.apply(this, invokeArgs);
        }
        const order = state.nextOrder++;
        state.pendingProductCalls += 1;
        try {
          const result = await state.originalInvoke.apply(this, invokeArgs);
          captureSnapshot(result, order);
          return result;
        } finally {
          finishProductCall();
        }
      };
      Object.defineProperty(observedInvoke, "length", {
        value: state.originalInvoke.length,
        configurable: true,
      });
      state.observedInvoke = observedInvoke;
      state.invokeHarnessOracle = (command, args, options) =>
        state.originalInvoke.call(internals, command, args, options);
      internals.invoke = observedInvoke;
      window.__hubFlow0ProductCanonicalObserver = state;
      try {
        state.eventId = await state.originalInvoke.call(internals, "plugin:event|listen", {
          event: "app-state-changed",
          target: { kind: "Any" },
          handler: state.handlerId,
        });
      } catch (error) {
        if (internals.invoke === observedInvoke) internals.invoke = state.originalInvoke;
        await state.awaitPendingProductCalls();
        internals.unregisterCallback(state.handlerId);
        state.records.length = 0;
        delete window.__hubFlow0ProductCanonicalObserver;
        throw error;
      }
    },
    { ownerAccountId, peerAccountId },
  );
}

/**
 * Invoke one harness-oracle command through the captured original bridge.
 * Concurrent product snapshot fetches continue through the observed wrapper
 * and cannot be mislabeled as harness work.
 */
export async function invokeFlow0ProductCanonicalOracle(page, command, args = {}) {
  assert.equal(typeof page?.evaluate, "function", "observer page is required");
  assertNonEmptyString(command, "oracle command");
  return page.evaluate(
    ({ name, payload }) => {
      const state = window.__hubFlow0ProductCanonicalObserver;
      if (state === undefined || typeof state.invokeHarnessOracle !== "function") {
        throw new Error("product-canonical observer is unavailable");
      }
      return state.invokeHarnessOracle(name, payload);
    },
    { name: command, payload: args },
  );
}

/**
 * Return bounded transient facts, then restore listener/bridge and erase
 * observer raw memory. Call once from a `finally` path.
 */
export async function takeFlow0ProductCanonicalObserver(page) {
  assert.equal(typeof page?.evaluate, "function", "observer page is required");
  return page.evaluate(async () => {
    const state = window.__hubFlow0ProductCanonicalObserver;
    if (state === undefined) throw new Error("product-canonical observer is unavailable");
    const internals = window.__TAURI_INTERNALS__;
    const result = {
      records: [],
      overflow: { events: false, productSnapshots: false },
      cleanup: {
        invokeRestored: false,
        unlistenAttempted: false,
        unlistenSucceeded: false,
        callbackUnregistered: false,
        globalDeleted: false,
      },
    };
    try {
      try {
        internals.unregisterCallback(state.handlerId);
        result.cleanup.callbackUnregistered = true;
      } catch {
        // Cleanup result is evidence; remaining cleanup still must run.
      }
      if (internals.invoke === state.observedInvoke) {
        internals.invoke = state.originalInvoke;
        result.cleanup.invokeRestored = true;
      }
      if (state.eventId !== null) {
        result.cleanup.unlistenAttempted = true;
        try {
          await state.originalInvoke.call(internals, "plugin:event|unlisten", {
            event: "app-state-changed",
            eventId: state.eventId,
          });
          result.cleanup.unlistenSucceeded = true;
        } catch {
          // Cleanup result is evidence; callback/global cleanup still must run.
        }
      }
      await state.awaitPendingProductCalls();
      result.records = state.records
        .sort((left, right) => left.order - right.order)
        .map(({ order: _order, ...record }) => structuredClone(record));
      result.overflow = { ...state.overflow };
    } finally {
      state.records.length = 0;
      state.invokeHarnessOracle = null;
      state.pendingResolvers.length = 0;
      delete window.__hubFlow0ProductCanonicalObserver;
      result.cleanup.globalDeleted = window.__hubFlow0ProductCanonicalObserver === undefined;
    }
    return result;
  });
}

export function sanitizeProductCanonicalCorrelation(value) {
  const clone = structuredClone(value);
  assertProductCanonicalCorrelation(clone);
  return deepFreeze(clone);
}

export function assertProductCanonicalCorrelation(value) {
  assertPlainObject(value, "product-canonical correlation");
  assert.deepEqual(Object.keys(value), [
    "resetCount",
    "sealed",
    "duplicateObserved",
    "attemptToken",
    "ownerToken",
    "peerToken",
    "event",
    "productSnapshot",
    "canonicalWitness",
    "peopleState",
    "frontendCanonicalSawAcceptedPeer",
  ]);
  assert.equal(value.resetCount, 1);
  assert.equal(value.sealed, true);
  assertBoolean(value.duplicateObserved, "duplicate observed");
  for (const key of ["attemptToken", "ownerToken", "peerToken"]) {
    assert.match(value[key], TOKEN, `${key} must be a HMAC token`);
  }
  assertEvent(value.event);
  assertProductSnapshot(value.productSnapshot);
  assertCanonicalWitness(value.canonicalWitness);
  assertPeopleState(value.peopleState);
  if (value.productSnapshot.afterRelevantEvent) {
    assert.equal(
      value.event.relevantCount > 0 &&
        value.event.accountMatched &&
        value.event.sessionStable &&
        (value.event.fullObserved || value.event.accountScopeObserved),
      true,
      "post-event product snapshot requires a relevant event",
    );
  }
  assertBoolean(value.frontendCanonicalSawAcceptedPeer, "frontend canonical success");
  assert.equal(value.duplicateObserved, deriveDuplicateObserved(value), "duplicate state must be derived");
  assert.equal(
    value.frontendCanonicalSawAcceptedPeer,
    deriveFrontendCanonicalSawAcceptedPeer(value),
    "frontend canonical success must be derived",
  );
  assert.doesNotMatch(
    JSON.stringify(value),
    /"(?:accountId|deviceId|sessionId|displayName|route|address|path|capability|seed|message(?:Body|Text)?|payload)"/u,
  );
}

function assertEvent(value) {
  assertPlainObject(value, "product-canonical event");
  assert.deepEqual(Object.keys(value), [
    "relevantCount",
    "accountMatched",
    "sessionStable",
    "fullObserved",
    "accountScopeObserved",
    "revisionToken",
  ]);
  assertCount(value.relevantCount);
  for (const key of ["accountMatched", "sessionStable", "fullObserved", "accountScopeObserved"]) {
    assertBoolean(value[key], `event ${key}`);
  }
  assert.ok(value.revisionToken === null || TOKEN.test(value.revisionToken));
  assert.equal(value.relevantCount === 0, value.revisionToken === null, "event revision token nullability is invalid");
  assert.equal(value.sessionStable && !value.accountMatched, false, "event session cannot be stable for another account");
  assert.equal(
    (value.fullObserved || value.accountScopeObserved) && value.relevantCount === 0,
    false,
    "event scope cannot be observed without a relevant event",
  );
  if (value.relevantCount > 0) {
    assert.equal(value.accountMatched, true, "relevant event must match the account");
    assert.equal(value.sessionStable, true, "relevant event must retain one stable session");
    assert.equal(
      value.fullObserved || value.accountScopeObserved,
      true,
      "relevant event must carry a qualifying scope",
    );
  }
}

function assertProductSnapshot(value) {
  assertPlainObject(value, "product snapshot");
  assert.deepEqual(Object.keys(value), [
    "completedCount",
    "afterRelevantEvent",
    "accountMatched",
    "revisionAtLeastEvent",
    "revisionMatchesOracle",
    "peerRowCount",
    "peerAccepted",
    "profilePresent",
  ]);
  assertCount(value.completedCount);
  for (const key of [
    "afterRelevantEvent",
    "accountMatched",
    "revisionAtLeastEvent",
    "revisionMatchesOracle",
    "peerAccepted",
    "profilePresent",
  ]) {
    assertBoolean(value[key], `product snapshot ${key}`);
  }
  assertCount(value.peerRowCount);
  if (value.completedCount === 0) {
    for (const key of [
      "afterRelevantEvent",
      "accountMatched",
      "revisionAtLeastEvent",
      "revisionMatchesOracle",
      "peerAccepted",
      "profilePresent",
    ]) {
      assert.equal(value[key], false, "unobserved product snapshot cannot claim a fact");
    }
    assert.equal(value.peerRowCount, 0);
  }
  if (!value.afterRelevantEvent) {
    for (const key of [
      "accountMatched",
      "revisionAtLeastEvent",
      "revisionMatchesOracle",
      "peerAccepted",
      "profilePresent",
    ]) {
      assert.equal(value[key], false, "pre-event snapshot cannot claim a correlated fact");
    }
    assert.equal(value.peerRowCount, 0);
  } else {
    assert.ok(value.completedCount > 0, "post-event snapshot requires a completed product fetch");
  }
  assert.equal(value.peerAccepted && value.peerRowCount !== 1, false, "accepted peer must be exact");
  assert.equal(value.profilePresent && value.peerRowCount !== 1, false, "profile presence must be exact");
}

function assertCanonicalWitness(value) {
  assertPlainObject(value, "canonical witness");
  assert.deepEqual(Object.keys(value), [
    "commandOpened",
    "fullPeerQueryEntered",
    "exactPeopleOptionCount",
    "exactMessageOptionCount",
    "fallbackTitleMatches",
    "queryCleared",
    "commandClosed",
  ]);
  for (const key of [
    "commandOpened",
    "fullPeerQueryEntered",
    "fallbackTitleMatches",
    "queryCleared",
    "commandClosed",
  ]) {
    assertBoolean(value[key], `canonical witness ${key}`);
  }
  assertCount(value.exactPeopleOptionCount);
  assertCount(value.exactMessageOptionCount);
  assert.equal(value.fullPeerQueryEntered && !value.commandOpened, false, "query requires Command Lens");
  assert.equal(
    value.fallbackTitleMatches &&
      (value.exactPeopleOptionCount !== 1 || value.exactMessageOptionCount !== 1),
    false,
    "fallback title requires exact peer options",
  );
}

function assertPeopleState(value) {
  assertPlainObject(value, "People state");
  assert.deepEqual(Object.keys(value), [
    "searchObserved",
    "searchEmpty",
    "acceptedTabVisible",
    "acceptedTabSelected",
  ]);
  for (const key of [
    "searchObserved",
    "searchEmpty",
    "acceptedTabVisible",
    "acceptedTabSelected",
  ]) {
    assertBoolean(value[key], `People state ${key}`);
  }
  assert.equal(value.searchEmpty && !value.searchObserved, false, "unobserved search cannot be empty");
  assert.equal(value.acceptedTabSelected && !value.acceptedTabVisible, false, "hidden Accepted tab cannot be selected");
}

function deriveDuplicateObserved(value) {
  return (
    value.productSnapshot.peerRowCount === 2 ||
    value.canonicalWitness.exactPeopleOptionCount === 2 ||
    value.canonicalWitness.exactMessageOptionCount === 2
  );
}

function deriveFrontendCanonicalSawAcceptedPeer(value) {
  const witness = value.canonicalWitness;
  return (
    !value.duplicateObserved &&
    witness.commandOpened &&
    witness.fullPeerQueryEntered &&
    witness.exactPeopleOptionCount === 1 &&
    witness.exactMessageOptionCount === 1 &&
    witness.queryCleared &&
    witness.commandClosed
  );
}

function registerContactSecrets(contacts, registerSecret) {
  for (const contact of contacts) {
    if (typeof contact?.accountId === "string" && contact.accountId.length > 0) {
      registerSecret(contact.accountId);
    }
    if (isPlainObject(contact?.profile)) {
      for (const value of Object.values(contact.profile)) {
        if (typeof value === "string" && value.length > 0) registerSecret(value);
      }
    }
  }
}

function assertRevision(value, location) {
  assert.ok(Number.isSafeInteger(value) && value >= 0, `${location} must be a non-negative integer`);
}

function assertSessionId(value, location) {
  assert.equal(
    (typeof value === "string" && value.length > 0) ||
      (Number.isSafeInteger(value) && value >= 0),
    true,
    `${location} must be a non-empty string or non-negative integer`,
  );
}

function assertNonEmptyString(value, location) {
  assert.equal(typeof value, "string", `${location} must be a string`);
  assert.ok(value.length > 0, `${location} must not be empty`);
}

function assertBoolean(value, location) {
  assert.equal(typeof value, "boolean", `${location} must be boolean`);
  return value;
}

function assertCount(value) {
  assert.equal(COUNT.has(value), true, "product-canonical count must be 0, 1, or 2");
  return value;
}

function saturatingCount(value) {
  assert.ok(Number.isSafeInteger(value) && value >= 0);
  return value >= 2 ? 2 : value;
}

function saturatingIncrement(value) {
  return saturatingCount(value + 1);
}

function isPlainObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value) &&
    Object.getPrototypeOf(value) === Object.prototype;
}

function assertPlainObject(value, location) {
  assert.equal(isPlainObject(value), true, `${location} must be a plain object`);
}

function deepFreeze(value) {
  if (value !== null && typeof value === "object" && !Object.isFrozen(value)) {
    Object.freeze(value);
    for (const child of Object.values(value)) deepFreeze(child);
  }
  return value;
}
