import assert from "node:assert/strict";
import { createHmac, randomBytes } from "node:crypto";

const TOKEN = /^[0-9a-f]{16}$/u;
const COUNT = new Set([0, 1, 2]);
const ORACLE_KEYS = [
  "acceptedOnA1",
  "acceptedOnA2",
  "acceptedOnB",
  "canonicalRowCount",
  "canonicalRowAccepted",
  "profilePresent",
  "profileNameMatchesExpected",
];

export function createFlow0MessageEntryCorrelation({
  runSecret = randomBytes(32),
  registerSecret = () => {},
} = {}) {
  let secret = Buffer.from(runSecret);
  assert.equal(secret.length, 32, "message-entry run secret must be 32 bytes");
  assert.equal(typeof registerSecret, "function", "message-entry secret registrar is required");
  registerSecret(secret.toString("hex"));

  let lifecycle = "new";
  let values = null;
  let raw = null;

  function reset() {
    assert.equal(lifecycle, "new", "message-entry correlation resets exactly once");
    lifecycle = "reset";
  }

  function begin({
    ownerAccountId,
    peerAccountId,
    expectedDisplayName,
    expectedActionName = `Message ${expectedDisplayName}`,
    canonicalRevision,
    acceptedOnA1,
    acceptedOnA2,
    acceptedOnB,
    canonicalContacts,
  }) {
    assert.equal(lifecycle, "reset", "message-entry correlation must reset before begin");
    assertNonEmptyString(ownerAccountId, "owner account id");
    assertNonEmptyString(peerAccountId, "peer account id");
    assertNonEmptyString(expectedDisplayName, "expected display name");
    assertNonEmptyString(expectedActionName, "expected action name");
    assert.ok(Number.isSafeInteger(canonicalRevision) && canonicalRevision >= 0);
    for (const accepted of [acceptedOnA1, acceptedOnA2, acceptedOnB]) {
      assert.equal(typeof accepted, "boolean");
    }
    assert.equal(
      acceptedOnA1 && acceptedOnA2 && acceptedOnB,
      true,
      "message-entry correlation begins only after A1/A2/B are accepted",
    );
    assert.ok(Array.isArray(canonicalContacts), "canonical contacts must be an array");

    registerSecret(ownerAccountId);
    registerSecret(peerAccountId);
    registerSecret(expectedDisplayName);
    registerSecret(expectedActionName);
    const attempt = randomBytes(16).toString("hex");
    registerSecret(attempt);
    raw = { ownerAccountId, peerAccountId, expectedDisplayName, expectedActionName };

    const matching = canonicalContacts.filter((item) => item?.accountId === peerAccountId);
    const canonical = matching.length === 1 ? matching[0] : null;
    const profile = canonical?.profile;
    const profilePresent = isPlainObject(profile);
    values = {
      resetCount: 1,
      sealed: false,
      duplicateObserved: false,
      attemptToken: token("attempt", attempt),
      ownerToken: token("owner", ownerAccountId),
      peerToken: token("peer", peerAccountId),
      revisionToken: token("revision", String(canonicalRevision)),
      oracle: {
        acceptedOnA1,
        acceptedOnA2,
        acceptedOnB,
        canonicalRowCount: saturatingCount(matching.length),
        canonicalRowAccepted: canonical?.state === "accepted",
        profilePresent,
        profileNameMatchesExpected:
          profilePresent && profile.displayName === expectedDisplayName,
      },
      acceptedTab: null,
      row: null,
      action: null,
      click: null,
      handoff: null,
      draft: null,
      readyForOnlinePairedDm: false,
    };
    lifecycle = "begun";
  }

  function recordAcceptedTab({ visible, selected }) {
    assertStage("begun", "accepted tab");
    values.acceptedTab = { visible: assertBoolean(visible), selected: assertBoolean(selected) };
    lifecycle = "tab";
  }

  function recordDomRow({ accountScopedRowCount, renderedName }) {
    assertStage("tab", "row");
    assertNullableString(renderedName, "rendered name");
    if (renderedName !== null) registerSecret(renderedName);
    values.row = {
      accountScopedRowCount: assertCount(accountScopedRowCount),
      renderedNameMatchesExpected: renderedName === raw.expectedDisplayName,
    };
    lifecycle = "row";
  }

  function recordAction({ count, visible, enabled, accessibleName }) {
    assertStage("row", "action");
    assertNullableString(accessibleName, "accessible action name");
    if (accessibleName !== null) registerSecret(accessibleName);
    values.action = {
      count: assertCount(count),
      visible: assertBoolean(visible),
      enabled: assertBoolean(enabled),
      accessibleNameMatchesExpected: accessibleName === raw.expectedActionName,
    };
    lifecycle = "action";
  }

  function recordClick({ dispatched }) {
    assertStage("action", "click");
    values.click = { dispatched: assertBoolean(dispatched) };
    lifecycle = "click";
  }

  function recordHandoff({
    classicSelected,
    canvasObservationAvailable,
    canvasSelected,
    expectedTargetObserved,
    acceptedEligibility,
  }) {
    assertStage("click", "handoff");
    const classic = assertBoolean(classicSelected);
    const canvasAvailable = assertBoolean(canvasObservationAvailable);
    const canvas = assertBoolean(canvasSelected);
    assert.equal(
      canvas && !canvasAvailable,
      false,
      "message-entry Canvas selection requires an observable Canvas target",
    );
    assert.equal(classic && canvas, false, "message-entry handoff is mutually exclusive");
    values.handoff = {
      classicSelected: classic,
      canvasObservationAvailable: canvasAvailable,
      canvasSelected: canvas,
      expectedTargetObserved: assertBoolean(expectedTargetObserved),
      acceptedEligibility: assertBoolean(acceptedEligibility),
    };
    lifecycle = "handoff";
  }

  function recordDraft({ count, visible, enabled }) {
    assertStage("handoff", "draft");
    values.draft = {
      count: assertCount(count),
      visible: assertBoolean(visible),
      enabled: assertBoolean(enabled),
    };
    lifecycle = "draft";
  }

  function seal() {
    assertStage("draft", "seal");
    values.duplicateObserved =
      values.oracle.canonicalRowCount === 2 ||
      values.row.accountScopedRowCount === 2 ||
      values.action.count === 2;
    values.readyForOnlinePairedDm = deriveReady(values);
    values.sealed = true;
    const output = sanitizeMessageEntryCorrelation(values);
    lifecycle = "sealed";
    return output;
  }

  function clear() {
    assert.notEqual(lifecycle, "cleared", "message-entry correlation is already cleared");
    secret.fill(0);
    raw = null;
    values = null;
    lifecycle = "cleared";
  }

  function token(domain, value) {
    assert.notEqual(lifecycle, "cleared", "message-entry correlation is cleared");
    return createHmac("sha256", secret)
      .update("hub.flow0.message-entry-correlation.v1\0", "utf8")
      .update(domain, "utf8")
      .update("\0", "utf8")
      .update(value, "utf8")
      .digest("hex")
      .slice(0, 16);
  }

  function assertStage(expected, next) {
    assert.notEqual(lifecycle, "cleared", "message-entry correlation is cleared");
    assert.notEqual(lifecycle, "sealed", "message-entry correlation is sealed");
    assert.equal(lifecycle, expected, `message-entry ${next} is out of order`);
  }

  return Object.freeze({
    reset,
    begin,
    recordAcceptedTab,
    recordDomRow,
    recordAction,
    recordClick,
    recordHandoff,
    recordDraft,
    seal,
    clear,
  });
}

export function sanitizeMessageEntryCorrelation(value) {
  const clone = structuredClone(value);
  assertMessageEntryCorrelation(clone);
  return deepFreeze(clone);
}

export function assertMessageEntryCorrelation(value) {
  assertPlainObject(value, "message-entry correlation");
  assert.deepEqual(Object.keys(value), [
    "resetCount",
    "sealed",
    "duplicateObserved",
    "attemptToken",
    "ownerToken",
    "peerToken",
    "revisionToken",
    "oracle",
    "acceptedTab",
    "row",
    "action",
    "click",
    "handoff",
    "draft",
    "readyForOnlinePairedDm",
  ]);
  assert.equal(value.resetCount, 1);
  assert.equal(value.sealed, true);
  assert.equal(typeof value.duplicateObserved, "boolean");
  for (const key of ["attemptToken", "ownerToken", "peerToken", "revisionToken"]) {
    assert.match(value[key], TOKEN, `${key} must be a HMAC token`);
  }
  assertOracle(value.oracle);
  assertExactBooleanObject(value.acceptedTab, ["visible", "selected"], "accepted tab");
  assertPlainObject(value.row, "message-entry row");
  assert.deepEqual(Object.keys(value.row), ["accountScopedRowCount", "renderedNameMatchesExpected"]);
  assertCount(value.row.accountScopedRowCount);
  assertBoolean(value.row.renderedNameMatchesExpected);
  assertPlainObject(value.action, "message-entry action");
  assert.deepEqual(Object.keys(value.action), [
    "count",
    "visible",
    "enabled",
    "accessibleNameMatchesExpected",
  ]);
  assertCount(value.action.count);
  for (const key of ["visible", "enabled", "accessibleNameMatchesExpected"]) {
    assertBoolean(value.action[key]);
  }
  assertExactBooleanObject(value.click, ["dispatched"], "message-entry click");
  assertExactBooleanObject(
    value.handoff,
    [
      "classicSelected",
      "canvasObservationAvailable",
      "canvasSelected",
      "expectedTargetObserved",
      "acceptedEligibility",
    ],
    "message-entry handoff",
  );
  assert.equal(
    value.handoff.classicSelected && value.handoff.canvasSelected,
    false,
    "message-entry handoff is mutually exclusive",
  );
  assert.equal(
    value.handoff.canvasSelected && !value.handoff.canvasObservationAvailable,
    false,
    "message-entry Canvas selection requires an observable Canvas target",
  );
  assertPlainObject(value.draft, "message-entry draft");
  assert.deepEqual(Object.keys(value.draft), ["count", "visible", "enabled"]);
  assertCount(value.draft.count);
  assertBoolean(value.draft.visible);
  assertBoolean(value.draft.enabled);
  assert.equal(typeof value.readyForOnlinePairedDm, "boolean");
  const duplicateObserved =
    value.oracle.canonicalRowCount === 2 ||
    value.row.accountScopedRowCount === 2 ||
    value.action.count === 2;
  assert.equal(value.duplicateObserved, duplicateObserved, "duplicate state must be derived");
  assert.equal(
    value.readyForOnlinePairedDm,
    deriveReady(value),
    "message-entry readiness must be derived",
  );
  const serialized = JSON.stringify(value);
  assert.doesNotMatch(serialized, /(?:\/|<|>|Message\s|capability|messageText|accountId|deviceId)/u);
}

function deriveReady(value) {
  const oneHandoff =
    value.handoff.classicSelected !== value.handoff.canvasSelected &&
    (!value.handoff.canvasSelected || value.handoff.canvasObservationAvailable);
  return (
    value.duplicateObserved === false &&
    value.oracle.acceptedOnA1 &&
    value.oracle.acceptedOnA2 &&
    value.oracle.acceptedOnB &&
    value.oracle.canonicalRowCount === 1 &&
    value.oracle.canonicalRowAccepted &&
    value.oracle.profilePresent &&
    value.oracle.profileNameMatchesExpected &&
    value.acceptedTab.visible &&
    value.acceptedTab.selected &&
    value.row.accountScopedRowCount === 1 &&
    value.row.renderedNameMatchesExpected &&
    value.action.count === 1 &&
    value.action.visible &&
    value.action.enabled &&
    value.action.accessibleNameMatchesExpected &&
    value.click.dispatched &&
    oneHandoff &&
    value.handoff.expectedTargetObserved &&
    value.handoff.acceptedEligibility &&
    value.draft.count === 1 &&
    value.draft.visible &&
    value.draft.enabled
  );
}

function assertOracle(value) {
  assertPlainObject(value, "message-entry oracle");
  assert.deepEqual(Object.keys(value), ORACLE_KEYS);
  for (const key of [
    "acceptedOnA1",
    "acceptedOnA2",
    "acceptedOnB",
    "canonicalRowAccepted",
    "profilePresent",
    "profileNameMatchesExpected",
  ]) {
    assertBoolean(value[key]);
  }
  assertCount(value.canonicalRowCount);
}

function assertExactBooleanObject(value, keys, location) {
  assertPlainObject(value, location);
  assert.deepEqual(Object.keys(value), keys);
  for (const key of keys) assertBoolean(value[key]);
}

function assertCount(value) {
  assert.equal(COUNT.has(value), true, "message-entry count must be 0, 1, or 2");
  return value;
}

function saturatingCount(value) {
  assert.ok(Number.isSafeInteger(value) && value >= 0);
  return value >= 2 ? 2 : value;
}

function assertBoolean(value) {
  assert.equal(typeof value, "boolean", "message-entry leaf must be boolean");
  return value;
}

function assertNonEmptyString(value, location) {
  assert.equal(typeof value, "string", `${location} must be a string`);
  assert.ok(value.length > 0, `${location} must not be empty`);
}

function assertNullableString(value, location) {
  assert.ok(value === null || typeof value === "string", `${location} must be a string or null`);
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
