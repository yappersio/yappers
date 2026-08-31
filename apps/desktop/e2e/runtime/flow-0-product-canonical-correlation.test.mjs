import assert from "node:assert/strict";

import {
  assertProductCanonicalCorrelation,
  createFlow0ProductCanonicalCorrelation,
  installFlow0ProductCanonicalObserver,
  invokeFlow0ProductCanonicalOracle,
  takeFlow0ProductCanonicalObserver,
} from "./flow-0-product-canonical-correlation.mjs";

const RAW = {
  owner: "owner-account-raw",
  peer: "peer-account-raw",
  session: "a2-session-raw",
  profile: "Peer Visible Name",
  query: "people search raw",
  route: "/messages/classic/peer-account-raw",
  capability: "capability-raw",
  message: "message body raw",
};

{
  const secrets = [];
  const correlation = createFlow0ProductCanonicalCorrelation({
    runSecret: Buffer.alloc(32, 7),
    registerSecret: (value) => secrets.push(value),
  });
  assert.throws(() => correlation.begin(beginInput()), /reset/u);
  const output = capture(correlation);
  assert.equal(output.frontendCanonicalSawAcceptedPeer, true);
  assert.equal(output.duplicateObserved, false);
  assert.equal(output.productSnapshot.profilePresent, true);
  assert.equal(Object.isFrozen(output), true);
  assert.doesNotMatch(
    JSON.stringify(output),
    /owner-account|peer-account|a2-session|Visible Name|people search|\/messages|capability|message body/u,
  );
  for (const value of [RAW.owner, RAW.peer, RAW.session, RAW.profile]) {
    assert.equal(secrets.includes(value), true, `missing secret registration for ${value}`);
  }
  assert.doesNotThrow(() => assertProductCanonicalCorrelation(output));
  assert.throws(() => correlation.recordEvent(event()), /out of order/u);
  assert.throws(() => correlation.seal(), /out of order/u);
  correlation.clear();
  assert.throws(() => correlation.clear(), /already cleared/u);
  assert.throws(() => correlation.recordPeopleState(people()), /out of order/u);
}

for (const [name, options] of [
  ["incomplete query", { lens: { query: "peer" } }],
  ["unrelated result group", { lens: { options: [{ id: "other:group", title: "Other" }] } }],
  ["missing People option", { lens: { options: [{ id: `message:${RAW.peer}`, title: fallback() }] } }],
  ["missing Messages option", { lens: { options: [{ id: `person:${RAW.peer}`, title: fallback() }] } }],
  ["duplicate People option", { lens: { options: [person(), person(), message()] } }],
  ["duplicate Messages option", { lens: { options: [person(), message(), message()] } }],
  ["two People and no Messages", { lens: { options: [person(), person()] } }],
  ["no People and two Messages", { lens: { options: [message(), message()] } }],
  ["query cleanup failed", { lens: { queryCleared: false } }],
  ["Command Lens close failed", { lens: { commandClosed: false } }],
  ["Command Lens did not open", { lens: { commandOpened: false, query: "" } }],
]) {
  const output = capture(newCorrelation(), options);
  assert.equal(output.frontendCanonicalSawAcceptedPeer, false, name);
  assert.doesNotThrow(() => assertProductCanonicalCorrelation(output), name);
}

for (const [name, options, expected] of [
  ["nonempty People search", { people: { search: RAW.query } }, { searchObserved: true, searchEmpty: false, acceptedTabVisible: true, acceptedTabSelected: true }],
  ["Accepted tab hidden", { people: { acceptedTabVisible: false, acceptedTabSelected: false } }, { searchObserved: true, searchEmpty: true, acceptedTabVisible: false, acceptedTabSelected: false }],
  ["Accepted tab unselected", { people: { acceptedTabVisible: true, acceptedTabSelected: false } }, { searchObserved: true, searchEmpty: true, acceptedTabVisible: true, acceptedTabSelected: false }],
]) {
  const output = capture(newCorrelation(), options);
  assert.deepEqual(output.peopleState, expected, name);
  assert.doesNotThrow(() => assertProductCanonicalCorrelation(output), name);
}

{
  const output = capture(newCorrelation(), {
    people: { searchObserved: false, search: "" },
  });
  assert.equal(output.peopleState.searchObserved, false);
  assert.equal(output.peopleState.searchEmpty, false);
}

{
  const output = capture(newCorrelation(), { event: { accountId: "other-account", sessionId: RAW.session } });
  assert.equal(output.event.relevantCount, 0, "wrong account must not qualify");
  assert.equal(output.event.accountMatched, false);
  assert.equal(output.event.sessionStable, false);
}

{
  const output = capture(newCorrelation(), { event: { sessionId: "other-session" } });
  assert.equal(output.event.relevantCount, 0, "unstable session must not qualify");
  assert.equal(output.event.accountMatched, true);
  assert.equal(output.event.sessionStable, false);
}

{
  const output = capture(newCorrelation(), { event: { full: false, accountScope: false } });
  assert.equal(output.event.relevantCount, 0, "unscoped event must not qualify");
  assert.equal(output.event.revisionToken, null);
}

{
  const output = capture(newCorrelation(), { snapshotBeforeEvent: true });
  assert.equal(output.productSnapshot.afterRelevantEvent, false);
  assert.equal(output.productSnapshot.revisionAtLeastEvent, false);
}

{
  const correlation = newCorrelation();
  correlation.reset();
  correlation.begin(beginInput());
  correlation.recordProductSnapshot(snapshotInput());
  correlation.recordEvent(event());
  correlation.recordProductSnapshot(snapshotInput());
  correlation.recordCommandLens(lens());
  correlation.recordPeopleState(people());
  const output = correlation.seal();
  assert.equal(output.productSnapshot.completedCount, 2);
  assert.equal(output.productSnapshot.afterRelevantEvent, true);
  assert.equal(output.productSnapshot.peerAccepted, true);
  correlation.clear();
}

{
  const correlation = newCorrelation();
  correlation.reset();
  correlation.begin(beginInput());
  correlation.recordEvent(event({ revision: 8 }));
  correlation.recordProductSnapshot(
    snapshotInput({
      revision: 8,
      oracleRevision: 9,
      contacts: [contact({ state: "pending" })],
    }),
  );
  correlation.recordEvent(event({ revision: 9 }));
  correlation.recordProductSnapshot(
    snapshotInput({ revision: 9, oracleRevision: 9, contacts: [contact()] }),
  );
  correlation.recordCommandLens(lens());
  correlation.recordPeopleState(people());
  const output = correlation.seal();
  assert.equal(output.productSnapshot.revisionMatchesOracle, true);
  assert.equal(output.productSnapshot.peerAccepted, true);
  correlation.clear();
}

{
  const output = capture(newCorrelation(), { noSnapshot: true, noEvent: true });
  assert.equal(output.event.relevantCount, 0);
  assert.equal(output.productSnapshot.completedCount, 0);
  assert.equal(output.frontendCanonicalSawAcceptedPeer, true);
}

for (const [name, options] of [
  ["missing peer in product snapshot", { contacts: [] }],
  ["nonaccepted product peer", { contacts: [contact({ state: "pending" })] }],
  ["duplicate product peer", { contacts: [contact(), contact()] }],
]) {
  const output = capture(newCorrelation(), options);
  assert.equal(output.productSnapshot.peerAccepted, false, name);
  assert.doesNotThrow(() => assertProductCanonicalCorrelation(output), name);
}

{
  const output = capture(newCorrelation(), { contacts: [contact({ profile: null })] });
  assert.equal(output.productSnapshot.profilePresent, false);
  assert.equal(output.canonicalWitness.fallbackTitleMatches, true);
  assert.equal(output.frontendCanonicalSawAcceptedPeer, true, "null profile is informational only");
}

{
  const output = capture(newCorrelation(), {
    contacts: [contact({ profile: null })],
    lens: {
      options: [
        { id: `person:${RAW.peer}`, title: RAW.profile },
        { id: `message:${RAW.peer}`, title: RAW.profile },
      ],
    },
  });
  assert.equal(output.canonicalWitness.fallbackTitleMatches, false);
  assert.equal(output.frontendCanonicalSawAcceptedPeer, true);
}

{
  const correlation = newCorrelation();
  correlation.reset();
  correlation.begin(beginInput());
  correlation.recordProductSnapshot({ ...snapshotInput(), source: "harness_oracle" });
  correlation.recordEvent(event());
  correlation.recordProductSnapshot(snapshotInput());
  correlation.recordCommandLens(lens());
  correlation.recordPeopleState(people());
  const output = correlation.seal();
  assert.equal(output.productSnapshot.completedCount, 1, "harness oracle must be excluded");
  assert.equal(output.productSnapshot.afterRelevantEvent, true);
  assert.equal(output.productSnapshot.revisionAtLeastEvent, true);
  assert.equal(output.productSnapshot.revisionMatchesOracle, true);
  correlation.clear();
}

{
  const correlation = newCorrelation();
  correlation.reset();
  correlation.begin(beginInput());
  correlation.recordEvent(event());
  correlation.recordEvent(event({ sessionId: "conflicting-session", revision: 10 }));
  correlation.recordProductSnapshot(snapshotInput());
  correlation.recordCommandLens(lens());
  correlation.recordPeopleState(people());
  const output = correlation.seal();
  assert.equal(output.event.sessionStable, false);
  assert.equal(output.event.relevantCount, 0);
  correlation.clear();
}

{
  const correlation = newCorrelation();
  correlation.reset();
  correlation.begin(beginInput());
  correlation.recordProductSnapshot(snapshotInput());
  correlation.recordEvent(event());
  correlation.recordCommandLens(lens());
  correlation.recordPeopleState(people());
  const output = correlation.seal();
  assert.equal(output.productSnapshot.afterRelevantEvent, false);
  assert.equal(output.productSnapshot.revisionAtLeastEvent, false);
  correlation.clear();
}

{
  const correlation = newCorrelation();
  correlation.reset();
  correlation.begin(beginInput());
  correlation.recordEvent(event({ full: true, accountScope: false, revision: 9 }));
  correlation.recordEvent(event({ full: false, accountScope: true, revision: 10 }));
  correlation.recordProductSnapshot(snapshotInput());
  correlation.recordCommandLens(lens());
  correlation.recordPeopleState(people());
  const output = correlation.seal();
  assert.equal(output.event.relevantCount, 2);
  assert.equal(output.event.fullObserved, true);
  assert.equal(output.event.accountScopeObserved, true);
  assert.match(output.event.revisionToken, /^[0-9a-f]{16}$/u);
  correlation.clear();
}

{
  const output = capture(newCorrelation());
  for (const mutate of [
    (value) => { value.rawAccountId = RAW.owner; },
    (value) => { value.event.sessionId = RAW.session; },
    (value) => { value.productSnapshot.revision = 9; },
    (value) => { value.canonicalWitness.title = RAW.profile; },
    (value) => { value.peopleState.search = RAW.query; },
    (value) => { value.event.relevantCount = 3; },
    (value) => { value.event.accountMatched = false; },
    (value) => { value.event.sessionStable = false; },
    (value) => { value.productSnapshot.peerRowCount = -1; },
    (value) => { value.productSnapshot.afterRelevantEvent = false; },
    (value) => { value.canonicalWitness.exactPeopleOptionCount = 1.5; },
    (value) => { value.ownerToken = RAW.owner; },
    (value) => { value.event.revisionToken = null; },
    (value) => { value.productSnapshot.profilePresent = true; value.productSnapshot.peerRowCount = 0; },
    (value) => { value.canonicalWitness.fullPeerQueryEntered = false; },
    (value) => { value.frontendCanonicalSawAcceptedPeer = false; },
    (value) => { value.duplicateObserved = true; },
  ]) {
    const invalid = structuredClone(output);
    mutate(invalid);
    assert.throws(() => assertProductCanonicalCorrelation(invalid));
  }
}

{
  const correlation = newCorrelation();
  correlation.reset();
  assert.throws(() => correlation.reset(), /exactly once/u);
  correlation.begin(beginInput());
  assert.throws(() => correlation.begin(beginInput()), /before begin/u);
  assert.throws(() => correlation.seal(), /Command Lens is missing/u);
  correlation.recordEvent(event());
  assert.throws(() => correlation.recordEvent({ ...event(), revision: -1 }), /revision/u);
  correlation.recordProductSnapshot(snapshotInput());
  correlation.recordCommandLens(lens());
  assert.throws(() => correlation.recordCommandLens(lens()), /already recorded/u);
  assert.throws(() => correlation.seal(), /People state is missing/u);
  assert.throws(
    () => correlation.recordPeopleState({
      searchObserved: true,
      search: "",
      acceptedTabVisible: false,
      acceptedTabSelected: true,
    }),
    /hidden Accepted tab/u,
  );
  correlation.recordPeopleState(people());
  assert.equal(correlation.seal().frontendCanonicalSawAcceptedPeer, true);
  assert.throws(() => correlation.recordProductSnapshot(snapshotInput()), /out of order/u);
  correlation.clear();
}

{
  const correlation = newCorrelation();
  correlation.reset();
  correlation.begin(beginInput());
  correlation.clear();
  assert.throws(() => correlation.recordEvent(event()), /out of order/u);
  assert.throws(() => correlation.clear(), /already cleared/u);
}

{
  const left = capture(createFlow0ProductCanonicalCorrelation({ runSecret: Buffer.alloc(32, 1) }));
  const right = capture(createFlow0ProductCanonicalCorrelation({ runSecret: Buffer.alloc(32, 2) }));
  assert.notEqual(left.peerToken, right.peerToken, "run-local HMAC token did not rekey");
  assert.notEqual(left.event.revisionToken, right.event.revisionToken, "revision HMAC domain did not rekey");
}

await provesObserverCaptureAndCleanup();
await provesObserverRejectionAndDuplicateInstall();
await provesObserverOverflow();
await provesHarnessOraclesDoNotConsumeObserverBudget();
await provesObserverInvocationOrderingAndDrain();
await provesObserverFailureCleanup();
await provesObserverUnlistenCutoffIsLocalFirst();

{
  const invalid = structuredClone(capture(newCorrelation()));
  Object.assign(invalid.event, {
    relevantCount: 0,
    accountMatched: false,
    sessionStable: false,
    fullObserved: false,
    accountScopeObserved: false,
    revisionToken: null,
  });
  invalid.productSnapshot.afterRelevantEvent = true;
  assert.throws(
    () => assertProductCanonicalCorrelation(invalid),
    /post-event product snapshot requires a relevant event/u,
    "post-event product snapshot must retain causal event proof",
  );
}

process.stdout.write("Flow 0 product-canonical correlation tests passed.\n");

async function provesObserverCaptureAndCleanup() {
  const fake = installObserverPage();
  const original = window.__TAURI_INTERNALS__.invoke;
  const originalLength = original.length;
  await installFlow0ProductCanonicalObserver(fake.page, {
    ownerAccountId: RAW.owner,
    peerAccountId: RAW.peer,
  });
  assert.equal(window.__TAURI_INTERNALS__.invoke.length, originalLength);
  const passthroughOptions = { marker: "passthrough" };
  assert.equal(
    await window.__TAURI_INTERNALS__.invoke("other_command", { value: 1 }, passthroughOptions),
    "passthrough",
  );
  assert.equal(fake.calls.at(-1).receiver, window.__TAURI_INTERNALS__);
  assert.equal(fake.calls.at(-1).options, passthroughOptions);
  await window.__TAURI_INTERNALS__.invoke("get_app_snapshot", {});
  await invokeFlow0ProductCanonicalOracle(fake.page, "get_app_snapshot", {});
  fake.emit({
    revision: 10,
    accountId: RAW.owner,
    sessionId: 4,
    full: false,
    scopes: [{ kind: "account" }],
  });
  const observed = await takeFlow0ProductCanonicalObserver(fake.page);
  assert.deepEqual(observed.overflow, { events: false, productSnapshots: false });
  assert.deepEqual(observed.records, [
    snapshotRecord("product"),
    {
      kind: "event",
      accountId: RAW.owner,
      sessionId: 4,
      full: false,
      accountScope: true,
      revision: 10,
    },
  ]);
  assert.deepEqual(observed.cleanup, {
    invokeRestored: true,
    unlistenAttempted: true,
    unlistenSucceeded: true,
    callbackUnregistered: true,
    globalDeleted: true,
  });
  assert.equal(window.__TAURI_INTERNALS__.invoke, original);
  assert.equal(fake.callbacks.size, 0);
  assert.equal(window.__hubFlow0ProductCanonicalObserver, undefined);
  assert.deepEqual(fake.unlistenCalls, [{ event: "app-state-changed", eventId: 51 }]);
}

async function provesHarnessOraclesDoNotConsumeObserverBudget() {
  const fake = installObserverPage();
  await installFlow0ProductCanonicalObserver(fake.page, {
    ownerAccountId: RAW.owner,
    peerAccountId: RAW.peer,
  });
  for (let index = 0; index < 33; index += 1) {
    await invokeFlow0ProductCanonicalOracle(fake.page, "get_app_snapshot", {});
  }
  fake.emit({
    revision: 12,
    accountId: RAW.owner,
    sessionId: 4,
    full: false,
    scopes: [{ kind: "account" }],
  });
  await window.__TAURI_INTERNALS__.invoke("get_app_snapshot", {});
  const observed = await takeFlow0ProductCanonicalObserver(fake.page);
  assert.deepEqual(observed.overflow, { events: false, productSnapshots: false });
  assert.deepEqual(observed.records, [
    {
      kind: "event",
      accountId: RAW.owner,
      sessionId: 4,
      full: false,
      accountScope: true,
      revision: 12,
    },
    snapshotRecord("product"),
  ]);
}

async function provesObserverInvocationOrderingAndDrain() {
  const before = deferred();
  const fakeBefore = installObserverPage({ snapshotGate: before.promise });
  await installFlow0ProductCanonicalObserver(fakeBefore.page, {
    ownerAccountId: RAW.owner,
    peerAccountId: RAW.peer,
  });
  const preEventSnapshot = window.__TAURI_INTERNALS__.invoke("get_app_snapshot", {});
  fakeBefore.emit({
    revision: 10,
    accountId: RAW.owner,
    sessionId: 4,
    full: false,
    scopes: [{ kind: "account" }],
  });
  before.resolve();
  await preEventSnapshot;
  const beforeObserved = await takeFlow0ProductCanonicalObserver(fakeBefore.page);
  assert.equal(beforeObserved.records[0].kind, "productSnapshot");
  assert.equal(beforeObserved.records[1].kind, "event");

  const after = deferred();
  const fakeAfter = installObserverPage({ snapshotGate: after.promise });
  await installFlow0ProductCanonicalObserver(fakeAfter.page, {
    ownerAccountId: RAW.owner,
    peerAccountId: RAW.peer,
  });
  fakeAfter.emit({
    revision: 10,
    accountId: RAW.owner,
    sessionId: 4,
    full: false,
    scopes: [{ kind: "account" }],
  });
  const postEventSnapshot = window.__TAURI_INTERNALS__.invoke("get_app_snapshot", {});
  const taking = takeFlow0ProductCanonicalObserver(fakeAfter.page);
  after.resolve();
  await postEventSnapshot;
  const afterObserved = await taking;
  assert.equal(afterObserved.records[0].kind, "event");
  assert.equal(afterObserved.records[1].kind, "productSnapshot");
}

async function provesObserverRejectionAndDuplicateInstall() {
  const failure = new Error("snapshot rejection stays transparent");
  const fake = installObserverPage({ snapshotFailure: failure });
  await installFlow0ProductCanonicalObserver(fake.page, {
    ownerAccountId: RAW.owner,
    peerAccountId: RAW.peer,
  });
  await assert.rejects(
    window.__TAURI_INTERNALS__.invoke("get_app_snapshot", {}, { preserve: true }),
    (error) => error === failure,
  );
  await assert.rejects(
    installFlow0ProductCanonicalObserver(fake.page, {
      ownerAccountId: RAW.owner,
      peerAccountId: RAW.peer,
    }),
    /already installed/u,
  );
  const observed = await takeFlow0ProductCanonicalObserver(fake.page);
  assert.deepEqual(observed.records, []);
  assert.equal(observed.cleanup.invokeRestored, true);
  assert.equal(observed.cleanup.unlistenSucceeded, true);
}

async function provesObserverOverflow() {
  const fake = installObserverPage();
  await installFlow0ProductCanonicalObserver(fake.page, {
    ownerAccountId: RAW.owner,
    peerAccountId: RAW.peer,
  });
  for (let index = 0; index < 32; index += 1) {
    await window.__TAURI_INTERNALS__.invoke("get_app_snapshot", {});
  }
  await window.__TAURI_INTERNALS__.invoke("get_app_snapshot", {});
  fake.emit({
    revision: 12,
    accountId: RAW.owner,
    sessionId: 4,
    full: true,
    scopes: [],
  });
  const observed = await takeFlow0ProductCanonicalObserver(fake.page);
  assert.equal(observed.records.length, 32);
  assert.deepEqual(observed.overflow, { events: true, productSnapshots: true });
}

async function provesObserverFailureCleanup() {
  const fake = installObserverPage({ unlistenFailure: new Error("unlisten failed") });
  const original = window.__TAURI_INTERNALS__.invoke;
  await installFlow0ProductCanonicalObserver(fake.page, {
    ownerAccountId: RAW.owner,
    peerAccountId: RAW.peer,
  });
  const observed = await takeFlow0ProductCanonicalObserver(fake.page);
  assert.deepEqual(observed.cleanup, {
    invokeRestored: true,
    unlistenAttempted: true,
    unlistenSucceeded: false,
    callbackUnregistered: true,
    globalDeleted: true,
  });
  assert.equal(window.__TAURI_INTERNALS__.invoke, original);
  assert.equal(fake.callbacks.size, 0);
  assert.equal(window.__hubFlow0ProductCanonicalObserver, undefined);
}

async function provesObserverUnlistenCutoffIsLocalFirst() {
  const unlisten = deferred();
  const fake = installObserverPage({ unlistenGate: unlisten.promise });
  await installFlow0ProductCanonicalObserver(fake.page, {
    ownerAccountId: RAW.owner,
    peerAccountId: RAW.peer,
  });

  const taking = takeFlow0ProductCanonicalObserver(fake.page);
  await fake.unlistenStarted.promise;
  const callbackRegisteredAtCutoff = fake.callbacks.has(10);
  const eventDeliveredAtCutoff = fake.emitIfRegistered({
    revision: 10,
    accountId: RAW.owner,
    sessionId: 4,
    full: false,
    scopes: [{ kind: "account" }],
  });
  await window.__TAURI_INTERNALS__.invoke("get_app_snapshot", {});
  unlisten.resolve();

  const observed = await taking;
  assert.equal(callbackRegisteredAtCutoff, false, "local callback must unregister before backend unlisten");
  assert.equal(eventDeliveredAtCutoff, false, "cutoff event must not reach observer");
  assert.deepEqual(observed.records, [], "no observer record may cross teardown cutoff");
  assert.deepEqual(observed.cleanup, {
    invokeRestored: true,
    unlistenAttempted: true,
    unlistenSucceeded: true,
    callbackUnregistered: true,
    globalDeleted: true,
  });
}

function newCorrelation() {
  return createFlow0ProductCanonicalCorrelation({ runSecret: Buffer.alloc(32, 9) });
}

function capture(correlation, options = {}) {
  correlation.reset();
  correlation.begin(beginInput());
  if (options.snapshotBeforeEvent) correlation.recordProductSnapshot(snapshotInput(options));
  if (!options.noEvent) correlation.recordEvent(event(options.event));
  if (!options.noSnapshot && !options.snapshotBeforeEvent) {
    correlation.recordProductSnapshot(snapshotInput(options));
  }
  correlation.recordCommandLens(lens(options.lens));
  correlation.recordPeopleState(people(options.people));
  return correlation.seal();
}

function beginInput() {
  return { ownerAccountId: RAW.owner, peerAccountId: RAW.peer, sessionId: RAW.session };
}

function event(overrides = {}) {
  return {
    accountId: RAW.owner,
    sessionId: RAW.session,
    full: true,
    accountScope: false,
    revision: 9,
    ...overrides,
  };
}

function snapshotInput({ contacts = [contact()], ...overrides } = {}) {
  return {
    source: "product",
    accountId: RAW.owner,
    revision: 9,
    oracleRevision: 9,
    contacts,
    ...overrides,
  };
}

function contact({ state = "accepted", profile = { displayName: RAW.profile } } = {}) {
  return { accountId: RAW.peer, state, profile };
}

function lens(overrides = {}) {
  return {
    commandOpened: true,
    query: RAW.peer,
    options: [person(), message()],
    queryCleared: true,
    commandClosed: true,
    ...overrides,
  };
}

function person() {
  return { id: `person:${RAW.peer}`, title: fallback() };
}

function message() {
  return { id: `message:${RAW.peer}`, title: fallback() };
}

function fallback() {
  return RAW.peer.slice(0, 12);
}

function people(overrides = {}) {
  return {
    searchObserved: true,
    search: "",
    acceptedTabVisible: true,
    acceptedTabSelected: true,
    ...overrides,
  };
}

function snapshotRecord(source) {
  return {
    kind: "productSnapshot",
    source,
    accountId: RAW.owner,
    revision: 9,
    contacts: [
      {
        accountId: RAW.peer,
        state: "accepted",
        profile: { displayName: RAW.profile },
      },
    ],
  };
}

function installObserverPage({
  snapshotFailure = null,
  unlistenFailure = null,
  snapshotGate = null,
  unlistenGate = null,
} = {}) {
  const callbacks = new Map();
  const listeners = new Map();
  const calls = [];
  const unlistenCalls = [];
  const unlistenStarted = deferred();
  let callbackId = 10;
  globalThis.window = {
    __TAURI_INTERNALS__: {
      transformCallback(callback) {
        const id = callbackId;
        callbackId += 1;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id) {
        callbacks.delete(id);
      },
      async invoke(command, args, options) {
        calls.push({ command, args, options, receiver: this });
        if (command === "plugin:event|listen") {
          assert.deepEqual(args, {
            event: "app-state-changed",
            target: { kind: "Any" },
            handler: 10,
          });
          listeners.set(51, args.handler);
          return 51;
        }
        if (command === "plugin:event|unlisten") {
          unlistenCalls.push(args);
          unlistenStarted.resolve();
          if (unlistenFailure !== null) throw unlistenFailure;
          if (unlistenGate !== null) await unlistenGate;
          listeners.delete(args.eventId);
          return null;
        }
        if (command === "get_app_snapshot") {
          if (snapshotFailure !== null) throw snapshotFailure;
          if (snapshotGate !== null) await snapshotGate;
          return {
            revision: 9,
            account: {
              accountId: RAW.owner,
              contacts: [
                contact(),
                { accountId: "unrelated-account", state: "accepted", profile: { displayName: "Other" } },
              ],
            },
          };
        }
        return "passthrough";
      },
    },
  };
  return {
    callbacks,
    calls,
    unlistenCalls,
    unlistenStarted,
    page: { evaluate: async (operation, value) => operation(value) },
    emit(payload) {
      const handlerId = listeners.get(51);
      assert.notEqual(handlerId, undefined, "event listener is missing");
      callbacks.get(handlerId)({ payload });
    },
    emitIfRegistered(payload) {
      const handlerId = listeners.get(51);
      const callback = handlerId === undefined ? undefined : callbacks.get(handlerId);
      if (callback === undefined) return false;
      callback({ payload });
      return true;
    },
  };
}

function deferred() {
  let resolve;
  const promise = new Promise((accept) => {
    resolve = accept;
  });
  return { promise, resolve };
}
