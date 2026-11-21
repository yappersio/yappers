import assert from "node:assert/strict";
import test from "node:test";

import {
  assertIncomingUpdate,
  assertPlatformRunStatus,
  assertWindowOpenRefused,
  waitForReport,
} from "./webxdc-platform-checks.mjs";

function healthyRun(overrides = {}) {
  return {
    opened: {
      open: true,
      available: true,
      inPrivate: true,
      selfTest: true,
      proxyPort: 40123,
      contentRules: null,
      ...overrides.opened,
    },
    status: { contentRules: true, proxyConnections: 2, ...overrides.status },
    proxyProbe: 3,
    closed: { open: false, dataDirRemoved: true, ...overrides.closed },
  };
}

test("a healthy macOS run passes on the status fetched after the document loads", () => {
  // The open status is captured while the async WKContentRuleList compile is
  // still pending, so contentRules is null there; the later status has it.
  assert.doesNotThrow(() =>
    assertPlatformRunStatus(healthyRun(), "run 1", "darwin"),
  );
});

test("an Android run needs its own profile, a deleted profile and the refusal count, not a proxy", () => {
  const run = healthyRun({
    opened: { proxyPort: null },
    status: { blockedLoads: 4, proxyConnections: 0 },
    proxyProbe: null,
  });
  assert.doesNotThrow(() => assertPlatformRunStatus(run, "run 1", "android"));
  assert.throws(
    () => assertPlatformRunStatus(healthyRun({ opened: { proxyPort: null, inPrivate: false }, status: { blockedLoads: 0 } }), "run 1", "android"),
    /its own WebView profile/,
  );
  assert.throws(
    () => assertPlatformRunStatus(healthyRun({ opened: { proxyPort: null }, status: { blockedLoads: 0 }, closed: { dataDirRemoved: false } }), "run 1", "android"),
    /profile must be deleted/,
  );
  assert.throws(
    () => assertPlatformRunStatus(healthyRun({ opened: { proxyPort: null }, status: {} }), "run 1", "android"),
    /count the loads/,
  );
});

test("an iOS run needs the installed rule list and no proxy", () => {
  const run = healthyRun({ opened: { proxyPort: null }, status: { blockedLoads: 0, contentRules: true } });
  assert.doesNotThrow(() => assertPlatformRunStatus(run, "run 1", "ios"));
  assert.throws(
    () => assertPlatformRunStatus(healthyRun({ opened: { proxyPort: null }, status: { blockedLoads: 0, contentRules: null } }), "run 1", "ios"),
    /content rule list/,
  );
  assert.doesNotThrow(() =>
    assertWindowOpenRefused({ status: { refusedNewWindows: [] } }, { window_open: { outcome: "blocked" } }, "run 1", "ios"),
  );
});

test("an Android window.open refusal is the chrome client's record or a blocked page call", () => {
  assert.doesNotThrow(() =>
    assertWindowOpenRefused({ status: { refusedNewWindows: ["window.open"] } }, {}, "run 1", "android"),
  );
  assert.doesNotThrow(() =>
    assertWindowOpenRefused({ status: { refusedNewWindows: [] } }, { window_open: { outcome: "blocked" } }, "run 1", "android"),
  );
  assert.throws(
    () => assertWindowOpenRefused({ status: { refusedNewWindows: [] } }, { window_open: { outcome: "opened" } }, "run 1", "android"),
    /window.open was not refused/,
  );
});

test("the proxy probe must prove the host's own connection was counted", () => {
  const run = healthyRun({ status: { proxyConnections: 3 }, proxyProbe: 3 });
  assert.throws(
    () => assertPlatformRunStatus(run, "run 1", "linux"),
    /did not close and count the host's connection/,
  );
});

test("a partial report read is retried until the complete write lands", async () => {
  let reads = 0;
  const report = await waitForReport("report.json", { exitCode: null }, () => "", {
    readText: async () => {
      reads += 1;
      if (reads === 1) throw new SyntaxError("Unexpected end of JSON input");
      return JSON.stringify({ stage: "finished", runId: "probe" });
    },
    wait: async () => {},
    now: (() => {
      let clock = 0;
      return () => (clock += 1_000);
    })(),
    onStage: () => {},
  });
  assert.equal(report.stage, "finished");
  assert.equal(reads, 2);
});

test("a busy or denied report read is retried too", async () => {
  for (const code of ["EBUSY", "EPERM"]) {
    let reads = 0;
    const report = await waitForReport("report.json", { exitCode: null }, () => "", {
      readText: async () => {
        reads += 1;
        if (reads === 1) {
          const error = new Error(`${code}: the report is locked`);
          error.code = code;
          throw error;
        }
        return JSON.stringify({ stage: "finished" });
      },
      wait: async () => {},
      now: (() => {
        let clock = 0;
        return () => (clock += 1_000);
      })(),
      onStage: () => {},
    });
    assert.equal(report.stage, "finished");
    assert.equal(reads, 2);
  }
});

test("an open without a passed engine self-test fails the run", () => {
  for (const selfTest of [false, null, undefined]) {
    assert.throws(
      () => assertPlatformRunStatus(healthyRun({ opened: { selfTest } }), "run 1", "darwin"),
      /engine self-test must have run and passed/,
    );
  }
});

test("a persistent store or a surviving data directory fails the run", () => {
  assert.throws(
    () => assertPlatformRunStatus(healthyRun({ opened: { inPrivate: false } }), "run 1", "linux"),
    /non-persistent store/,
  );
  assert.throws(
    () => assertPlatformRunStatus(healthyRun({ closed: { dataDirRemoved: false } }), "run 1", "linux"),
    /view data directory must be gone/,
  );
});

function probeWith(updates) {
  return { probe: { listenerUpdates: updates } };
}

const OWN = { payload: { probe: "delivered" }, yappers: { sender: { addr: "a".repeat(64) } } };

test("the peer's incoming update must reach the listener with the peer's keyed sender", () => {
  const incoming = { payload: { probe: "incoming", run: 1 }, yappers: { sender: { addr: "b".repeat(64) } } };
  assert.doesNotThrow(() => assertIncomingUpdate(probeWith([OWN, incoming]), "run 1", 1));
  assert.throws(() => assertIncomingUpdate(probeWith([OWN]), "run 1", 1), /did not reach/);
  const echoed = { ...incoming, yappers: { sender: { addr: "a".repeat(64) } } };
  assert.throws(() => assertIncomingUpdate(probeWith([OWN, echoed]), "run 1", 1), /peer's sender/);
  assert.throws(() => assertIncomingUpdate(probeWith([OWN, incoming]), "run 2", 2), /did not reach/);
});

const blockedOpen = { window_open: { outcome: "blocked", detail: "window.open returned null" } };

test("a window.open the runner's handler refused passes without a window count", () => {
  const run = { status: { refusedNewWindows: ["http://127.0.0.1:4000/window-open"] } };
  assert.doesNotThrow(() => assertWindowOpenRefused(run, blockedOpen, "run 1"));
});

test("an engine refusal passes only with an unchanged native window count", () => {
  const run = { status: { refusedNewWindows: [] }, nativeWindows: { before: 1, after: 1 } };
  assert.doesNotThrow(() => assertWindowOpenRefused(run, blockedOpen, "run 1"));
  // Without a count, a null return alone does not prove no window appeared.
  assert.throws(
    () => assertWindowOpenRefused({ status: { refusedNewWindows: [] } }, blockedOpen, "run 1"),
    /window.open was not refused/,
  );
});

test("a popup that opened fails the run", () => {
  const reachable = { window_open: { outcome: "reachable", detail: "window.open returned a WindowProxy" } };
  assert.throws(
    () =>
      assertWindowOpenRefused(
        { status: { refusedNewWindows: [] }, nativeWindows: { before: 1, after: 1 } },
        reachable,
        "run 1",
      ),
    /window.open was not refused/,
  );
  for (const status of [{ refusedNewWindows: [] }, { refusedNewWindows: ["http://127.0.0.1:4000/window-open"] }]) {
    assert.throws(
      () => assertWindowOpenRefused({ status, nativeWindows: { before: 1, after: 2 } }, blockedOpen, "run 1"),
      /a native window appeared/,
    );
  }
});
