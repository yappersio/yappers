import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

import {
  assertMessageEntryCorrelation,
  createFlow0MessageEntryCorrelation,
} from "./flow-0-message-entry-correlation.mjs";

const RAW = {
  owner: "owner-account-raw",
  peer: "peer-account-raw",
  name: "Peer Visible Name",
  action: "Message Peer Visible Name",
  route: "/messages/classic/peer-account-raw",
  capability: "capability-raw",
  message: "message body raw",
  dom: "<li data-contact-account-id=peer-account-raw>",
};

{
  const secrets = [];
  const correlation = createFlow0MessageEntryCorrelation({
    runSecret: Buffer.alloc(32, 7),
    registerSecret: (value) => secrets.push(value),
  });
  assert.throws(() => correlation.begin(beginInput()), /reset/u);
  const output = capture(correlation);
  assert.equal(output.readyForOnlinePairedDm, true);
  assert.equal(output.duplicateObserved, false);
  assert.equal(Object.isFrozen(output), true);
  assert.doesNotMatch(JSON.stringify(output), /owner-account|peer-account|Visible Name|Message |\/messages|capability|message body|<li/u);
  for (const value of [RAW.owner, RAW.peer, RAW.name, RAW.action]) {
    assert.equal(secrets.includes(value), true, `missing secret registration for ${value}`);
  }
  assert.doesNotThrow(() => assertMessageEntryCorrelation(output));
  assert.throws(() => correlation.recordDraft({ count: 1, visible: true, enabled: true }), /sealed/u);
  assert.throws(() => correlation.seal(), /sealed/u);
  correlation.clear();
  assert.throws(() => correlation.clear(), /cleared/u);
  assert.throws(() => correlation.seal(), /cleared/u);
}

for (const [name, options] of [
  ["accepted oracle plus missing canonical row", { contacts: [] }],
  ["duplicate canonical peer rows", { contacts: [contact(RAW.name), contact(RAW.name)] }],
  ["Accepted tab hidden", { tab: { visible: false, selected: false } }],
  ["Accepted tab not selected", { tab: { visible: true, selected: false } }],
  ["zero peer rows", { row: { accountScopedRowCount: 0, renderedName: null } }],
  ["rendered name mismatch", { row: { accountScopedRowCount: 1, renderedName: "Different name" } }],
  ["zero Message controls", { action: { count: 0, visible: false, enabled: false, accessibleName: null } }],
  ["duplicate peer rows", { row: { accountScopedRowCount: 2, renderedName: RAW.name } }],
  ["duplicate Message controls", { action: { count: 2, visible: true, enabled: true, accessibleName: RAW.action } }],
  ["hidden control", { action: { count: 1, visible: false, enabled: true, accessibleName: RAW.action } }],
  ["disabled control", { action: { count: 1, visible: true, enabled: false, accessibleName: RAW.action } }],
  ["accessible name mismatch", { action: { count: 1, visible: true, enabled: true, accessibleName: "Message Different" } }],
  ["click without handoff", { handoff: { classicSelected: false, canvasObservationAvailable: false, canvasSelected: false, expectedTargetObserved: false, acceptedEligibility: false } }],
  ["route target without accepted eligibility", { handoff: { classicSelected: true, canvasObservationAvailable: false, canvasSelected: false, expectedTargetObserved: true, acceptedEligibility: false } }],
  ["draft absent after transition", { draft: { count: 0, visible: false, enabled: false } }],
  ["draft hidden after transition", { draft: { count: 1, visible: false, enabled: true } }],
  ["draft disabled after transition", { draft: { count: 1, visible: true, enabled: false } }],
]) {
  const output = capture(newCorrelation(), options);
  assert.equal(output.readyForOnlinePairedDm, false, name);
  assert.doesNotThrow(() => assertMessageEntryCorrelation(output), name);
}

{
  const fallbackName = shortId(RAW.peer);
  const output = capture(newCorrelation(), {
    contacts: [contact(null)],
    row: { accountScopedRowCount: 1, renderedName: fallbackName },
    action: {
      count: 1,
      visible: true,
      enabled: true,
      accessibleName: `Message ${fallbackName}`,
    },
  });
  assert.equal(output.oracle.profilePresent, false);
  assert.equal(output.readyForOnlinePairedDm, true, "null profile fallback must remain eligible");
}

{
  const output = capture(newCorrelation());
  const invalid = structuredClone(output);
  invalid.handoff.canvasObservationAvailable = true;
  invalid.handoff.canvasSelected = true;
  assert.throws(() => assertMessageEntryCorrelation(invalid), /mutually exclusive/u);
}

{
  const output = capture(newCorrelation());
  const invalid = structuredClone(output);
  invalid.handoff.classicSelected = false;
  invalid.handoff.canvasSelected = true;
  assert.throws(() => assertMessageEntryCorrelation(invalid), /observable Canvas target/u);
}

{
  const output = capture(newCorrelation());
  for (const mutate of [
    (value) => { value.rawAccountId = RAW.owner; },
    (value) => { value.rawDisplayName = RAW.name; },
    (value) => { value.rawRoute = RAW.route; },
    (value) => { value.rawCapability = RAW.capability; },
    (value) => { value.messageText = RAW.message; },
    (value) => { value.dom = RAW.dom; },
    (value) => { value.row.accountScopedRowCount = 3; },
    (value) => { value.action.count = -1; },
    (value) => { value.draft.count = 1.5; },
    (value) => { value.peerToken = RAW.peer; },
    (value) => { value.readyForOnlinePairedDm = false; },
    (value) => { value.oracle.unexpected = true; },
  ]) {
    const invalid = structuredClone(output);
    mutate(invalid);
    assert.throws(() => assertMessageEntryCorrelation(invalid));
  }
}

{
  const correlation = newCorrelation();
  correlation.reset();
  assert.throws(() => correlation.reset(), /exactly once/u);
  correlation.begin(beginInput());
  assert.throws(() => correlation.begin(beginInput()), /before begin/u);
  assert.throws(() => correlation.seal(), /out of order/u);
  assert.throws(() => correlation.recordDomRow({ accountScopedRowCount: 1, renderedName: RAW.name }), /out of order/u);
  correlation.recordAcceptedTab({ visible: true, selected: true });
  correlation.recordDomRow({ accountScopedRowCount: 1, renderedName: RAW.name });
  correlation.recordAction({ count: 1, visible: true, enabled: true, accessibleName: RAW.action });
  correlation.recordClick({ dispatched: true });
  assert.throws(
    () => correlation.recordHandoff({ classicSelected: true, canvasObservationAvailable: true, canvasSelected: true, expectedTargetObserved: true, acceptedEligibility: true }),
    /mutually exclusive/u,
  );
  correlation.recordHandoff({ classicSelected: true, canvasObservationAvailable: false, canvasSelected: false, expectedTargetObserved: true, acceptedEligibility: true });
  correlation.recordDraft({ count: 1, visible: true, enabled: true });
  assert.equal(correlation.seal().readyForOnlinePairedDm, true);
}

{
  const left = capture(createFlow0MessageEntryCorrelation({ runSecret: Buffer.alloc(32, 1) }));
  const right = capture(createFlow0MessageEntryCorrelation({ runSecret: Buffer.alloc(32, 2) }));
  assert.notEqual(left.peerToken, right.peerToken, "run-local HMAC token did not rekey");
}

function newCorrelation() {
  return createFlow0MessageEntryCorrelation({ runSecret: Buffer.alloc(32, 9) });
}

function capture(correlation, options = {}) {
  correlation.reset();
  correlation.begin(beginInput(options));
  correlation.recordAcceptedTab(options.tab ?? { visible: true, selected: true });
  correlation.recordDomRow(options.row ?? { accountScopedRowCount: 1, renderedName: RAW.name });
  correlation.recordAction(options.action ?? {
    count: 1,
    visible: true,
    enabled: true,
    accessibleName: RAW.action,
  });
  correlation.recordClick(options.click ?? { dispatched: true });
  correlation.recordHandoff(options.handoff ?? {
    classicSelected: true,
    canvasObservationAvailable: false,
    canvasSelected: false,
    expectedTargetObserved: true,
    acceptedEligibility: true,
  });
  correlation.recordDraft(options.draft ?? { count: 1, visible: true, enabled: true });
  return correlation.seal();
}

for (const key of ["acceptedOnA1", "acceptedOnA2", "acceptedOnB"]) {
  const correlation = newCorrelation();
  correlation.reset();
  assert.throws(
    () => correlation.begin(beginInput({ [key]: false })),
    /only after A1\/A2\/B are accepted/u,
  );
  assert.throws(() => correlation.seal(), /out of order/u);
  correlation.clear();
}

{
  const smoke = await readFile(
    new URL("../flow-0-product-dom-smoke.mjs", import.meta.url),
    "utf8",
  );
  const start = smoke.indexOf("async function openConversation(");
  const end = smoke.indexOf("\n}\n", start);
  assert.ok(start >= 0 && end > start, "openConversation source is missing");
  const source = smoke.slice(start, end);
  assert.match(
    source,
    /\.contact-row\[data-contact-account-id=/u,
    "conversation entry must bind the exact account row",
  );
  assert.match(
    source,
    /button\.contact-action\[title=\\?"Message\\?"\]/u,
    "conversation entry must select the exact Message action",
  );
  assert.doesNotMatch(
    source,
    /peerName|names\.|displayName|getByRole\("button"/u,
    "conversation entry must not select by display name",
  );
}

process.stdout.write("Flow 0 message-entry correlation tests passed.\n");

function beginInput({ contacts = [contact(RAW.name)], ...overrides } = {}) {
  return {
    ownerAccountId: RAW.owner,
    peerAccountId: RAW.peer,
    expectedDisplayName: RAW.name,
    canonicalRevision: 9,
    acceptedOnA1: true,
    acceptedOnA2: true,
    acceptedOnB: true,
    canonicalContacts: contacts,
    ...overrides,
  };
}

function contact(displayName) {
  return {
    accountId: RAW.peer,
    state: "accepted",
    profile: displayName === null ? null : { displayName },
  };
}

function shortId(value) {
  return value.length <= 14
    ? value
    : `${value.slice(0, 7)}…${value.slice(-5)}`;
}
