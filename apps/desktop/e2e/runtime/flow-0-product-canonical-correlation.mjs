import assert from "node:assert/strict";
import { createHmac, randomBytes } from "node:crypto";

const TOKEN = /^[0-9a-f]{16}$/u;
const OPTION_COUNT = new Set([0, 1, 2]);
const CAPACITY_MAX = 32;

/** Same synchronous evaluator is serialized by Playwright and called by tests. */
export function evaluateFlow0ProductCanonicalPage(envelope, hooks) {
  const optionSource = envelope.option;
  const optionClone = structuredClone(optionSource);
  const exactOptions = Object.freeze(
    Array.isArray(optionClone?.exactOptions)
      ? optionClone.exactOptions.slice(0, 2).map((item) =>
          Object.freeze({
            kind: item?.kind === "people" || item?.kind === "messages" ? item.kind : "invalid",
            domId: typeof item?.domId === "string" ? item.domId : "",
          }),
        )
      : [],
  );
  const option = Object.freeze({
    enabled: optionClone?.enabled === true,
    evaluationId:
      Number.isSafeInteger(optionClone?.evaluationId) && optionClone.evaluationId >= 0
        ? optionClone.evaluationId
        : null,
    capacity:
      Number.isSafeInteger(optionClone?.capacity) &&
      optionClone.capacity >= 1 &&
      optionClone.capacity <= 32
        ? optionClone.capacity
        : 0,
    expectedQuery:
      typeof optionClone?.expectedQuery === "string" ? optionClone.expectedQuery : "",
    exactOptions,
  });
  const documentSnapshot = globalThis.document;
  const state = option.enabled ? createEnabledState(option) : null;
  const controller = Object.freeze({
    observe: (kind) => state?.observe(kind) ?? false,
    cutoff: () => state?.cutoff(),
    finalize: (disposition) => state?.finalize(disposition) ?? null,
    readTerminal: () => state?.readTerminal() ?? null,
  });
  let disposition = "completed";
  let product = emptyProduct("completed");
  let observer = null;

  try {
    hooks?.afterOptionCapture?.(option);
    assertCapturedOption(option);
    hooks?.beforeObservations?.(controller);
    const command = documentSnapshot?.querySelector("#command-lens");
    const input = documentSnapshot?.querySelector(
      "#command-lens input[role='combobox']",
    );
    const query = typeof input?.value === "string" ? input.value : "";
    const elements = Array.from(
      documentSnapshot?.querySelectorAll("#command-lens .command-result") ?? [],
    );
    const observations = [];
    for (const expected of option.exactOptions) {
      let count = 0;
      for (const element of elements) {
        if (element?.id !== expected.domId || count >= 2) continue;
        const title = element.querySelector?.("strong")?.textContent;
        if (typeof title !== "string" || title.length === 0) {
          throw new Error("command option title unavailable");
        }
        count += 1;
        observations.push({ kind: expected.kind, title });
        controller.observe(expected.kind);
      }
    }
    product = {
      status: "completed",
      commandOpened: command !== null && command !== undefined,
      query,
      fullQueryEntered: query === option.expectedQuery,
      options: observations,
      exactPeopleOptionCount: saturatingCount(
        observations.filter((item) => item.kind === "people").length,
      ),
      exactMessageOptionCount: saturatingCount(
        observations.filter((item) => item.kind === "messages").length,
      ),
    };
    hooks?.afterObservations?.(controller);
    controller.cutoff();
    hooks?.afterCutoff?.(controller);
  } catch (error) {
    disposition = error?.name === "AbortError" ? "cancelled" : "capture_failed";
    product = emptyProduct(disposition);
  } finally {
    controller.cutoff();
    hooks?.beforeFinalization?.(controller);
    observer = controller.finalize(disposition);
    hooks?.afterFinalization?.(controller, observer);
  }
  return Object.freeze({
    evaluationId: option.evaluationId,
    product,
    observer,
  });

  function createEnabledState(captured) {
    let phase = "open";
    let terminal = null;
    const seen = [];
    let overflow = false;

    return Object.freeze({
      observe(kind) {
        if (phase !== "open") return false;
        if (!/^(?:people|messages|auxiliary)$/u.test(kind)) return false;
        if (seen.includes(kind)) return true;
        if (seen.length >= captured.capacity) {
          overflow = true;
          return false;
        }
        seen.push(kind);
        return true;
      },
      cutoff() {
        if (phase === "open") phase = "cutoff";
      },
      finalize(finalDisposition) {
        if (terminal !== null) return terminal;
        phase = "terminal";
        terminal = Object.freeze({
          evaluationId: captured.evaluationId,
          enabled: true,
          terminal: true,
          finalizationCount: 1,
          observationCount: seen.length,
          overflow,
          disposition: finalDisposition,
        });
        seen.length = 0;
        return terminal;
      },
      readTerminal() {
        return terminal;
      },
    });
  }

  function assertCapturedOption(captured) {
    if (
      captured.evaluationId === null ||
      captured.capacity === 0 ||
      captured.expectedQuery.length === 0 ||
      captured.exactOptions.length !== 2 ||
      captured.exactOptions[0].kind !== "people" ||
      captured.exactOptions[1].kind !== "messages" ||
      captured.exactOptions.some((item) => item.domId.length === 0)
    ) {
      throw new Error("invalid observer option");
    }
  }

  function emptyProduct(status) {
    return {
      status,
      commandOpened: false,
      query: "",
      fullQueryEntered: false,
      options: [],
      exactPeopleOptionCount: 0,
      exactMessageOptionCount: 0,
    };
  }

  function saturatingCount(value) {
    return value >= 2 ? 2 : value;
  }
}

export async function captureFlow0ProductCanonicalEvaluation(page, option) {
  assert.equal(typeof page?.evaluate, "function", "observer page is required");
  return page.evaluate(evaluateFlow0ProductCanonicalPage, { option });
}

export function createFlow0ProductCanonicalCorrelation({
  runSecret = randomBytes(32),
  registerSecret = () => {},
} = {}) {
  let secret = Buffer.from(runSecret);
  assert.equal(secret.length, 32, "product-canonical run secret must be 32 bytes");
  assert.equal(typeof registerSecret, "function", "secret registrar is required");
  registerSecret(secret.toString("hex"));
  let lifecycle = "new";
  let rawPeerAccountId = null;
  let values = null;
  let evaluationFingerprint = null;

  function reset() {
    assert.equal(lifecycle, "new", "product-canonical correlation resets exactly once");
    lifecycle = "reset";
  }

  function begin({ ownerAccountId, peerAccountId }) {
    assert.equal(lifecycle, "reset", "product-canonical correlation must reset before begin");
    assertNonEmptyString(ownerAccountId, "owner account id");
    assertNonEmptyString(peerAccountId, "peer account id");
    registerSecret(ownerAccountId);
    registerSecret(peerAccountId);
    const attempt = randomBytes(16).toString("hex");
    registerSecret(attempt);
    rawPeerAccountId = peerAccountId;
    values = {
      resetCount: 1,
      sealed: false,
      attemptToken: token("attempt", attempt),
      ownerToken: token("owner", ownerAccountId),
      peerToken: token("peer", peerAccountId),
      observer: null,
      canonicalWitness: null,
      peopleState: null,
      frontendCanonicalSawAcceptedPeer: false,
    };
    lifecycle = "observing";
  }

  function recordEvaluation({ evaluationId, product, observer }) {
    assertObserving("evaluation");
    assert.ok(Number.isSafeInteger(evaluationId) && evaluationId >= 0);
    assertAtomicProduct(product);
    assertTransientObserver(observer);
    assert.equal(observer.evaluationId, evaluationId, "evaluation identity mismatch");
    const fingerprint = token(
      "evaluation-record",
      JSON.stringify({ evaluationId, product, observer }),
    );
    if (values.observer !== null) {
      assert.equal(fingerprint, evaluationFingerprint, "duplicate evaluation changed evidence");
      return;
    }
    evaluationFingerprint = fingerprint;
    if (product.query.length > 0) registerSecret(product.query);
    for (const item of product.options) registerSecret(item.title);
    const people = product.options.filter((item) => item.kind === "people");
    const messages = product.options.filter((item) => item.kind === "messages");
    const fallbackTitle = rawPeerAccountId.slice(0, 12);
    values.observer = {
      evaluationToken: token("evaluation", String(evaluationId)),
      enabled: observer.enabled,
      terminal: observer.terminal,
      finalizationCount: observer.finalizationCount,
      observationCount: observer.observationCount,
      overflow: observer.overflow,
      disposition: observer.disposition,
    };
    values.canonicalWitness = {
      commandOpened: product.commandOpened,
      fullPeerQueryEntered:
        product.query === rawPeerAccountId && product.fullQueryEntered,
      exactPeopleOptionCount: product.exactPeopleOptionCount,
      exactMessageOptionCount: product.exactMessageOptionCount,
      fallbackTitleMatches:
        people.length === 1 &&
        messages.length === 1 &&
        people[0].title === fallbackTitle &&
        messages[0].title === fallbackTitle,
    };
  }

  function recordPeopleState({ searchObserved, search, acceptedTabVisible, acceptedTabSelected }) {
    assertObserving("People state");
    assert.equal(values.peopleState, null, "People state is already recorded");
    assertBoolean(searchObserved, "People search observed");
    assert.equal(typeof search, "string", "People search must be a string");
    assertBoolean(acceptedTabVisible, "Accepted tab visible");
    assertBoolean(acceptedTabSelected, "Accepted tab selected");
    if (search.length > 0) registerSecret(search);
    values.peopleState = {
      searchObserved,
      searchEmpty: searchObserved && search.length === 0,
      acceptedTabVisible,
      acceptedTabSelected,
    };
  }

  function seal() {
    assertObserving("seal");
    assert.notEqual(values.observer, null, "evaluation evidence is missing");
    assert.notEqual(values.canonicalWitness, null, "canonical witness is missing");
    assert.notEqual(values.peopleState, null, "People state is missing");
    values.frontendCanonicalSawAcceptedPeer = deriveFrontendCanonicalSuccess(values);
    values.sealed = true;
    const output = sanitizeProductCanonicalCorrelation(values);
    secret.fill(0);
    lifecycle = "sealed";
    return output;
  }

  function clear() {
    assert.notEqual(lifecycle, "cleared", "product-canonical correlation is already cleared");
    secret.fill(0);
    rawPeerAccountId = null;
    values = null;
    evaluationFingerprint = null;
    lifecycle = "cleared";
  }

  function token(domain, value) {
    assert.notEqual(lifecycle, "cleared", "product-canonical correlation is cleared");
    return createHmac("sha256", secret)
      .update("hub.flow0.evaluation-terminal.v1\0", "utf8")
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
    recordEvaluation,
    recordPeopleState,
    seal,
    clear,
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
    "attemptToken",
    "ownerToken",
    "peerToken",
    "observer",
    "canonicalWitness",
    "peopleState",
    "frontendCanonicalSawAcceptedPeer",
  ]);
  assert.equal(value.resetCount, 1);
  assert.equal(value.sealed, true);
  for (const key of ["attemptToken", "ownerToken", "peerToken"]) {
    assert.match(value[key], TOKEN, `${key} must be a HMAC token`);
  }
  assertRetainedObserver(value.observer);
  assertCanonicalWitness(value.canonicalWitness);
  assertPeopleState(value.peopleState);
  assertBoolean(value.frontendCanonicalSawAcceptedPeer, "frontend canonical success");
  assert.equal(
    value.frontendCanonicalSawAcceptedPeer,
    deriveFrontendCanonicalSuccess(value),
    "frontend canonical success must be derived",
  );
  assert.doesNotMatch(
    JSON.stringify(value),
    /"(?:accountId|evaluationId|address|path|message|plaintext|secret|handle|payload|query|title)"/u,
  );
}

function deriveFrontendCanonicalSuccess(value) {
  const observer = value.observer;
  const witness = value.canonicalWitness;
  return (
    observer.enabled &&
    observer.terminal &&
    observer.finalizationCount === 1 &&
    observer.disposition === "completed" &&
    witness.commandOpened &&
    witness.fullPeerQueryEntered &&
    witness.exactPeopleOptionCount === 1 &&
    witness.exactMessageOptionCount === 1
  );
}

function assertAtomicProduct(value) {
  assertPlainObject(value, "atomic product observation");
  assert.deepEqual(Object.keys(value), [
    "status",
    "commandOpened",
    "query",
    "fullQueryEntered",
    "options",
    "exactPeopleOptionCount",
    "exactMessageOptionCount",
  ]);
  assert.equal(value.status, "completed");
  assertBoolean(value.commandOpened, "command opened");
  assert.equal(typeof value.query, "string");
  assertBoolean(value.fullQueryEntered, "full query entered");
  assertOptionCount(value.exactPeopleOptionCount);
  assertOptionCount(value.exactMessageOptionCount);
  assert.ok(Array.isArray(value.options) && value.options.length <= 4);
  for (const item of value.options) {
    assertPlainObject(item, "product option");
    assert.deepEqual(Object.keys(item), ["kind", "title"]);
    assert.match(item.kind, /^(?:people|messages)$/u);
    assertNonEmptyString(item.title, "product option title");
  }
}

function assertTransientObserver(value) {
  assertPlainObject(value, "transient observer");
  assert.deepEqual(Object.keys(value), [
    "evaluationId",
    "enabled",
    "terminal",
    "finalizationCount",
    "observationCount",
    "overflow",
    "disposition",
  ]);
  assert.ok(Number.isSafeInteger(value.evaluationId) && value.evaluationId >= 0);
  assertBoolean(value.enabled, "observer enabled");
  assertBoolean(value.terminal, "observer terminal");
  assert.equal(value.enabled, true);
  assert.equal(value.terminal, true);
  assert.equal(value.finalizationCount, 1);
  assert.ok(
    Number.isSafeInteger(value.observationCount) &&
      value.observationCount >= 0 &&
      value.observationCount <= CAPACITY_MAX,
  );
  assertBoolean(value.overflow, "observer overflow");
  assert.match(value.disposition, /^(?:completed|capture_failed|cancelled)$/u);
}

function assertRetainedObserver(value) {
  assertPlainObject(value, "retained observer");
  assert.deepEqual(Object.keys(value), [
    "evaluationToken",
    "enabled",
    "terminal",
    "finalizationCount",
    "observationCount",
    "overflow",
    "disposition",
  ]);
  assert.match(value.evaluationToken, TOKEN);
  assertTransientObserver({
    evaluationId: 0,
    enabled: value.enabled,
    terminal: value.terminal,
    finalizationCount: value.finalizationCount,
    observationCount: value.observationCount,
    overflow: value.overflow,
    disposition: value.disposition,
  });
}

function assertCanonicalWitness(value) {
  assertPlainObject(value, "canonical witness");
  assert.deepEqual(Object.keys(value), [
    "commandOpened",
    "fullPeerQueryEntered",
    "exactPeopleOptionCount",
    "exactMessageOptionCount",
    "fallbackTitleMatches",
  ]);
  for (const key of ["commandOpened", "fullPeerQueryEntered", "fallbackTitleMatches"]) {
    assertBoolean(value[key], `canonical witness ${key}`);
  }
  assertOptionCount(value.exactPeopleOptionCount);
  assertOptionCount(value.exactMessageOptionCount);
}

function assertPeopleState(value) {
  assertPlainObject(value, "People state");
  assert.deepEqual(Object.keys(value), [
    "searchObserved",
    "searchEmpty",
    "acceptedTabVisible",
    "acceptedTabSelected",
  ]);
  for (const key of Object.keys(value)) assertBoolean(value[key], `People state ${key}`);
  assert.equal(value.searchEmpty && !value.searchObserved, false);
  assert.equal(value.acceptedTabSelected && !value.acceptedTabVisible, false);
}

function assertNonEmptyString(value, location) {
  assert.equal(typeof value, "string", `${location} must be a string`);
  assert.ok(value.length > 0, `${location} must not be empty`);
}

function assertBoolean(value, location) {
  assert.equal(typeof value, "boolean", `${location} must be boolean`);
}

function assertOptionCount(value) {
  assert.equal(OPTION_COUNT.has(value), true, "option count must be 0, 1, or 2");
}

function saturatingCount(value) {
  assert.ok(Number.isSafeInteger(value) && value >= 0);
  return value >= 2 ? 2 : value;
}

function isPlainObject(value) {
  return (
    value !== null &&
    typeof value === "object" &&
    !Array.isArray(value) &&
    Object.getPrototypeOf(value) === Object.prototype
  );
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
