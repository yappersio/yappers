import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const observerModule = await import("./flow-0-product-canonical-correlation.mjs");
const {
  assertProductCanonicalCorrelation,
  captureFlow0ProductCanonicalEvaluation,
  createFlow0ProductCanonicalCorrelation,
  evaluateFlow0ProductCanonicalPage,
} = observerModule;

assert.equal(
  typeof evaluateFlow0ProductCanonicalPage,
  "function",
  "evaluation-owned terminal evaluator is required",
);
assert.equal(
  typeof captureFlow0ProductCanonicalEvaluation,
  "function",
  "page-evaluation wrapper is required",
);

const RAW = {
  owner: "owner-account-raw",
  peer: "peer-account-raw",
  title: "Peer Visible Name",
  address: "127.0.0.1:43123",
  path: "C:\\secret\\file.txt",
  message: "message plaintext raw",
  secret: "observer-secret-raw",
};

provesFreshZeroObservationSealsOnce();
provesObservedEvaluationSealsOnce();
provesCutoffBeforeAndAfterObservation();
provesOptionSnapshotIsEvaluationLocal();
await provesWrapperCapturesOnlyInsideEvaluation();
provesFinalizerGuardAndPublicationOrder();
provesCompletionFailureAndCancellation();
await provesPageDestructionRejectsIncompleteEvidence();
provesDisabledAndEnabledProductEquality();
provesCapacitySaturationIsProductNeutral();
provesEvaluationIdentityAndRedaction();
await provesCommandLensReadinessRequiresExactPair();
await provesDeviceRevokeUsesExactLedgerIdentity();
await provesDiscardedDesignsDidNotReturn();

process.stdout.write("Flow 0 evaluation-owned terminal seal tests passed.\n");

function provesFreshZeroObservationSealsOnce() {
  installDom({ query: RAW.peer, options: [] });
  const result = evaluateFlow0ProductCanonicalPage(envelope({ evaluationId: 1 }));
  assert.equal(result.observer.observationCount, 0);
  assert.equal(result.observer.finalizationCount, 1);
  assert.equal(result.observer.terminal, true);
  assert.equal(Object.isFrozen(result.observer), true);
}

function provesObservedEvaluationSealsOnce() {
  installDom({ query: RAW.peer, options: exactDomOptions(RAW.peer, RAW.title) });
  const result = evaluateFlow0ProductCanonicalPage(envelope({ evaluationId: 2 }), {
    afterObservations(controller) {
      assert.equal(controller.observe("people"), true);
      assert.equal(controller.observe("messages"), true);
    },
  });
  assert.equal(result.observer.observationCount, 2);
  assert.equal(result.observer.finalizationCount, 1);
  assert.equal(result.observer.disposition, "completed");
}

async function provesWrapperCapturesOnlyInsideEvaluation() {
  installDom({ query: RAW.peer, options: exactDomOptions(RAW.peer, RAW.title) });
  let queryReads = 0;
  const counted = evaluationOption({ evaluationId: 15, expectedQuery: RAW.peer });
  Object.defineProperty(counted, "expectedQuery", {
    enumerable: true,
    configurable: true,
    get() {
      queryReads += 1;
      return RAW.peer;
    },
  });
  const directPage = {
    evaluate: async (operation, value) => operation(value),
  };
  const countedResult = await captureFlow0ProductCanonicalEvaluation(directPage, counted);
  assert.equal(queryReads, 1, "wrapper must not inspect option before evaluation capture");
  assert.equal(countedResult.product.fullQueryEntered, true);

  installDom({ query: "next-peer", options: exactDomOptions("next-peer", "Next Peer") });
  const mutable = evaluationOption({ evaluationId: 16, expectedQuery: RAW.peer });
  const mutatingPage = {
    evaluate: async (operation, value) => {
      Object.assign(
        value.option,
        evaluationOption({ evaluationId: 17, expectedQuery: "next-peer" }),
      );
      return operation(value);
    },
  };
  const mutated = await captureFlow0ProductCanonicalEvaluation(mutatingPage, mutable);
  assert.equal(mutated.evaluationId, 17);
  assert.equal(mutated.product.fullQueryEntered, true);
}

function provesCutoffBeforeAndAfterObservation() {
  installDom({ query: RAW.peer, options: exactDomOptions(RAW.peer, RAW.title) });
  const before = evaluateFlow0ProductCanonicalPage(envelope({ evaluationId: 3 }), {
    beforeObservations(controller) {
      controller.cutoff();
    },
  });
  assert.equal(before.observer.observationCount, 0);
  assert.equal(before.observer.finalizationCount, 1);

  const after = evaluateFlow0ProductCanonicalPage(envelope({ evaluationId: 4 }), {
    afterCutoff(controller) {
      assert.equal(controller.observe("auxiliary"), false);
      assert.equal(controller.observe("people"), false);
    },
  });
  assert.equal(after.observer.observationCount, 2);
  assert.equal(after.observer.finalizationCount, 1);
}

function provesOptionSnapshotIsEvaluationLocal() {
  installDom({ query: RAW.peer, options: exactDomOptions(RAW.peer, RAW.title) });
  const option = evaluationOption({ evaluationId: 5, expectedQuery: RAW.peer });
  let reads = 0;
  const source = {
    get option() {
      reads += 1;
      return option;
    },
  };
  const first = evaluateFlow0ProductCanonicalPage(source, {
    afterOptionCapture(captured) {
      assert.equal(Object.isFrozen(captured), true);
      assert.equal(Object.isFrozen(captured.exactOptions), true);
      assert.equal(Object.isFrozen(captured.exactOptions[0]), true);
      Object.assign(
        option,
        evaluationOption({ evaluationId: 6, expectedQuery: "next-peer" }),
      );
    },
  });
  assert.equal(reads, 1);
  assert.equal(first.product.query, RAW.peer);
  assert.equal(first.product.fullQueryEntered, true);

  installDom({ query: "next-peer", options: exactDomOptions("next-peer", "Next Peer") });
  const second = evaluateFlow0ProductCanonicalPage(source);
  assert.equal(reads, 2);
  assert.equal(second.evaluationId, 6);
  assert.equal(second.product.query, "next-peer");
  assert.equal(second.product.fullQueryEntered, true);
  assert.equal(second.observer.finalizationCount, 1);
}

function provesFinalizerGuardAndPublicationOrder() {
  installDom({ query: RAW.peer, options: exactDomOptions(RAW.peer, RAW.title) });
  let firstSnapshot = null;
  const result = evaluateFlow0ProductCanonicalPage(envelope({ evaluationId: 7 }), {
    beforeFinalization(controller) {
      assert.equal(controller.readTerminal(), null);
    },
    afterFinalization(controller, snapshot) {
      firstSnapshot = snapshot;
      assert.equal(controller.finalize("capture_failed"), snapshot);
      assert.equal(controller.finalize("cancelled"), snapshot);
      assert.equal(snapshot.finalizationCount, 1);
      assert.equal(Object.isFrozen(snapshot), true);
    },
  });
  assert.equal(result.observer, firstSnapshot);
  assert.equal(result.observer.disposition, "completed");
}

function provesCompletionFailureAndCancellation() {
  for (const [evaluationId, thrown, disposition] of [
    [8, null, "completed"],
    [9, Object.assign(new Error("raw typed failure"), { code: "typed_failure" }), "capture_failed"],
    [10, Object.assign(new Error("raw cancellation"), { name: "AbortError" }), "cancelled"],
  ]) {
    installDom({ query: RAW.peer, options: exactDomOptions(RAW.peer, RAW.title) });
    const hooks =
      thrown === null
        ? undefined
        : { afterObservations: () => { throw thrown; } };
    const result = evaluateFlow0ProductCanonicalPage(envelope({ evaluationId }), hooks);
    assert.equal(result.observer.disposition, disposition);
    assert.equal(result.observer.finalizationCount, 1);
    assert.equal(result.observer.terminal, true);
    if (thrown !== null) assert.equal(result.observer.observationCount, 2);
    assert.doesNotMatch(JSON.stringify(result.observer), /raw typed|raw cancellation/u);
  }
}

async function provesPageDestructionRejectsIncompleteEvidence() {
  const page = {
    evaluate: async () => {
      throw Object.assign(new Error("page destroyed"), { code: "PAGE_CLOSED" });
    },
  };
  await assert.rejects(
    captureFlow0ProductCanonicalEvaluation(page, evaluationOption({ evaluationId: 11 })),
    /page destroyed/u,
  );
  const incomplete = correlationInput();
  incomplete.observer.finalizationCount = 0;
  assert.throws(() => assertProductCanonicalCorrelation(incomplete));
}

function provesDisabledAndEnabledProductEquality() {
  installDom({ query: RAW.peer, options: exactDomOptions(RAW.peer, RAW.title) });
  const disabled = evaluateFlow0ProductCanonicalPage(
    envelope({ enabled: false, evaluationId: 12 }),
  );
  const enabled = evaluateFlow0ProductCanonicalPage(envelope({ evaluationId: 12 }));
  assert.deepEqual(enabled.product, disabled.product);
  assert.equal(disabled.observer, null);
  assert.equal(enabled.observer.finalizationCount, 1);
  assert.equal(globalThis.__observerDomMutationCount, 0);
}

function provesCapacitySaturationIsProductNeutral() {
  installDom({ query: RAW.peer, options: exactDomOptions(RAW.peer, RAW.title) });
  const disabled = evaluateFlow0ProductCanonicalPage(
    envelope({ enabled: false, evaluationId: 13, capacity: 1 }),
  );
  const saturated = evaluateFlow0ProductCanonicalPage(
    envelope({ evaluationId: 13, capacity: 1 }),
    {
      afterObservations(controller) {
        controller.observe("auxiliary");
      },
    },
  );
  assert.equal(saturated.observer.observationCount, 1);
  assert.equal(saturated.observer.overflow, true);
  assert.equal(saturated.observer.finalizationCount, 1);
  assert.deepEqual(saturated.product, disabled.product);
}

function provesEvaluationIdentityAndRedaction() {
  installDom({ query: RAW.peer, options: exactDomOptions(RAW.peer, RAW.title) });
  const evaluation = evaluateFlow0ProductCanonicalPage(envelope({ evaluationId: 14 }));
  assert.equal(evaluation.evaluationId, 14);
  assert.equal(evaluation.observer.evaluationId, 14);

  const secrets = [];
  const correlation = createFlow0ProductCanonicalCorrelation({
    runSecret: Buffer.alloc(32, 7),
    registerSecret: (value) => secrets.push(value),
  });
  correlation.reset();
  correlation.begin({ ownerAccountId: RAW.owner, peerAccountId: RAW.peer });
  correlation.recordEvaluation(evaluation);
  correlation.recordEvaluation(evaluation);
  const changedEvaluation = structuredClone(evaluation);
  changedEvaluation.product.query = "different-query";
  assert.throws(
    () => correlation.recordEvaluation(changedEvaluation),
    /duplicate evaluation changed evidence/u,
  );
  correlation.recordPeopleState({
    searchObserved: true,
    search: "",
    acceptedTabVisible: true,
    acceptedTabSelected: true,
  });
  const output = correlation.seal();
  assert.equal(output.frontendCanonicalSawAcceptedPeer, true);
  assert.match(output.observer.evaluationToken, /^[0-9a-f]{16}$/u);
  assert.doesNotThrow(() => assertProductCanonicalCorrelation(output));
  assert.doesNotMatch(
    JSON.stringify(output),
    /owner-account|peer-account|127\.0\.0\.1|secret\\file|message plaintext|observer-secret|Peer Visible/u,
  );
  assert.equal(secrets.includes(RAW.owner), true);
  assert.equal(secrets.includes(RAW.peer), true);
  assert.equal(secrets.includes(RAW.title), true);
  correlation.clear();
}

async function provesDiscardedDesignsDidNotReturn() {
  const moduleSource = await readFile(
    new URL("./flow-0-product-canonical-correlation.mjs", import.meta.url),
    "utf8",
  );
  const smokeSource = await readFile(
    new URL("../flow-0-product-dom-smoke.mjs", import.meta.url),
    "utf8",
  );
  const forbidden = [
    /installFlow0ProductCanonicalObserver/u,
    /takeFlow0ProductCanonicalObserver/u,
    /invokeFlow0ProductCanonicalOracle/u,
    /__hubFlow0ProductCanonicalObserver/u,
    /internals\.invoke\s*=(?!=)/u,
    /recordProductSnapshot/u,
    /data-source-revision/u,
    /sourceRevisionAtLeastEvent/u,
    /outer.*finaliz/iu,
    /fallback.*finaliz/iu,
  ];
  for (const pattern of forbidden) {
    assert.equal(pattern.test(moduleSource), false, `discarded module pattern returned: ${pattern}`);
    assert.equal(pattern.test(smokeSource), false, `discarded smoke pattern returned: ${pattern}`);
  }
}

async function provesCommandLensReadinessRequiresExactPair() {
  const smoke = await readFile(
    new URL("../flow-0-product-dom-smoke.mjs", import.meta.url),
    "utf8",
  );
  const start = smoke.indexOf("await page.waitForFunction(", smoke.indexOf("observeProductCanonicalCommandLens"));
  const end = smoke.indexOf("record = await captureFlow0ProductCanonicalEvaluation", start);
  assert.ok(start >= 0 && end > start, "Command Lens readiness source is missing");
  const readiness = smoke.slice(start, end);
  assert.match(
    readiness,
    /expectedOptionIds\.every/u,
    "readiness must require the complete exact option pair",
  );
  assert.doesNotMatch(
    readiness,
    /expectedOptionIds\.some|command-empty/u,
    "transient partial/empty results cannot satisfy readiness",
  );
}

async function provesDeviceRevokeUsesExactLedgerIdentity() {
  const smoke = await readFile(
    new URL("../flow-0-product-dom-smoke.mjs", import.meta.url),
    "utf8",
  );
  const start = smoke.indexOf("async function revokeDeviceVisible(");
  const end = smoke.indexOf("\n}\n", start);
  assert.ok(start >= 0 && end > start, "revokeDeviceVisible source is missing");
  const source = smoke.slice(start, end);
  assert.match(source, /device-ledger/u, "revoke must use one product surface");
  assert.match(source, /data-focus-target/u, "revoke must bind exact device identity");
  assert.match(source, /assert\.equal\(await row\.count\(\), 1/u);
  // The ledger row is addressed by the exact device id and generation tuple, and the revoke is
  // confirmed through the shared alert dialog named for that device.
  assert.match(source, /device:\$\{deviceId\}:\$\{generation\}/u);
  assert.match(source, /getByRole\("alertdialog"/u);
  assert.doesNotMatch(
    source,
    /Open Device|hasNotText/u,
    "revoke cannot select duplicated controls by display text",
  );
}

function envelope(overrides = {}) {
  return { option: evaluationOption(overrides) };
}

function evaluationOption({
  enabled = true,
  evaluationId,
  expectedQuery = RAW.peer,
  capacity = 8,
} = {}) {
  return {
    enabled,
    evaluationId,
    capacity,
    expectedQuery,
    exactOptions: [
      { kind: "people", domId: commandOptionDomId(`person:${expectedQuery}`) },
      { kind: "messages", domId: commandOptionDomId(`message:${expectedQuery}`) },
    ],
  };
}

function exactDomOptions(peer, title) {
  return [
    { id: commandOptionDomId(`person:${peer}`), title },
    { id: commandOptionDomId(`message:${peer}`), title },
  ];
}

function installDom({ query, options }) {
  let current = { query, options };
  globalThis.__observerDomMutationCount = 0;
  globalThis.document = {
    querySelector(selector) {
      if (selector === "#command-lens") return {};
      if (selector === "#command-lens input[role='combobox']") {
        return { value: current.query };
      }
      return null;
    },
    querySelectorAll(selector) {
      if (selector !== "#command-lens .command-result") return [];
      return current.options.map((option) => ({
        id: option.id,
        querySelector(childSelector) {
          return childSelector === "strong" ? { textContent: option.title } : null;
        },
      }));
    },
  };
  return {
    set(next) {
      current = next;
    },
  };
}

function commandOptionDomId(id) {
  return `command-option-${id.replace(/[^A-Za-z0-9_-]/gu, "-")}`;
}

function correlationInput() {
  return {
    resetCount: 1,
    sealed: true,
    attemptToken: "a".repeat(16),
    ownerToken: "b".repeat(16),
    peerToken: "c".repeat(16),
    observer: {
      evaluationToken: "d".repeat(16),
      enabled: true,
      terminal: true,
      finalizationCount: 1,
      observationCount: 0,
      overflow: false,
      disposition: "completed",
    },
    canonicalWitness: {
      commandOpened: true,
      fullPeerQueryEntered: true,
      exactPeopleOptionCount: 1,
      exactMessageOptionCount: 1,
      fallbackTitleMatches: false,
    },
    peopleState: {
      searchObserved: true,
      searchEmpty: true,
      acceptedTabVisible: true,
      acceptedTabSelected: true,
    },
    frontendCanonicalSawAcceptedPeer: true,
  };
}
