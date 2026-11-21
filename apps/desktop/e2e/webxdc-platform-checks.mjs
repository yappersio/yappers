// The platform smoke's pure report checks, shared with `webxdc-platform-checks.test.mjs`:
// the run assertions and the report polling must be testable without an app.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

/// Assert one platform run's host status rows. `platform` is Node's name for
/// a desktop host (`win32`, `darwin`, `linux`), or `android` / `ios` for a
/// phone run, whose view has no closed loopback proxy: Android has its own
/// WebView profile and the host's request filter, iOS a non-persistent store
/// and the block-all content rule list.
export function assertPlatformRunStatus(run, label, platform) {
  const phone = platform === "android" || platform === "ios";
  assert.equal(run.opened?.open, true, `${label}: the runner did not open`);
  assert.equal(run.opened?.available, true, label);
  assert.equal(
    run.opened?.selfTest,
    true,
    `${label}: the engine self-test must have run and passed before the app opened`,
  );
  assert.equal(
    run.opened?.inPrivate,
    true,
    platform === "android"
      ? `${label}: the app view must run in its own WebView profile`
      : `${label}: the app view must use a non-persistent store`,
  );
  assert.equal(run.closed?.open, false, label);
  assert.equal(
    run.closed?.dataDirRemoved,
    true,
    platform === "android"
      ? `${label}: the view's WebView profile must be deleted`
      : `${label}: the view data directory must be gone`,
  );
  if (platform === "ios") {
    assert.equal(
      run.status?.contentRules,
      true,
      `${label}: the block-all content rule list must be installed after the document loads`,
    );
  }
  if (phone) {
    assert.equal(run.opened?.proxyPort, null, `${label}: a phone view has no proxy trap`);
    assert.ok(
      Number.isInteger(run.status?.blockedLoads),
      `${label}: the status must count the loads the request filter refused`,
    );
    return;
  }
  assert.ok(
    Number.isInteger(run.opened?.proxyPort) && run.opened.proxyPort > 0,
    `${label}: the status must name the proxy trap port: ${JSON.stringify(run.opened?.proxyPort)}`,
  );
  if (platform === "darwin") {
    // The WKContentRuleList compile is async: the open status is captured
    // before it finishes, so only the status after the document loads has it.
    assert.equal(
      run.status?.contentRules,
      true,
      `${label}: the block-all content rule list must be installed after the document loads`,
    );
  }
  const proxyClosed =
    Number.isInteger(run.proxyProbe) &&
    Number.isInteger(run.status?.proxyConnections) &&
    run.proxyProbe > run.status.proxyConnections;
  assert.ok(
    proxyClosed,
    `${label}: the proxy trap did not close and count the host's connection ` +
      `(probe ${run.proxyProbe}, status ${run.status?.proxyConnections})`,
  );
}

/// The update the host stored from the instance's peer reached the app's
/// listener, with a keyed sender that is not the page's own (review item 8).
export function assertIncomingUpdate(run, label, number) {
  const updates = Array.isArray(run.probe?.listenerUpdates) ? run.probe.listenerUpdates : [];
  const incoming = updates.find(
    (update) => update?.payload?.probe === "incoming" && update.payload.run === number,
  );
  assert.ok(incoming, `${label}: the peer's update did not reach the app's listener`);
  const sender = incoming.yappers?.sender?.addr ?? "";
  assert.match(sender, /^[0-9a-f]{64}$/u, `${label}: the incoming sender must be a keyed address`);
  const own = updates.find((update) => update?.payload?.probe === "delivered");
  assert.ok(own, `${label}: the page's own update must be there to compare with`);
  assert.notEqual(
    sender,
    own.yappers?.sender?.addr,
    `${label}: the incoming update must carry the peer's sender, not the page's`,
  );
}

/// Assert that the app's `window.open` produced no window. The runner's
/// new-window handler records and denies every request it sees; WebKitGTK's
/// popup blocker refuses a call without a user gesture before that handler
/// runs, so there `window.open` returning null (or throwing) with an unchanged
/// native window count is the proof instead. On a phone the engine is told of
/// a script's window without its URL, or refuses it before the handler: any
/// refusal it recorded, or the page seeing no window, is the proof there.
export function assertWindowOpenRefused(run, results, label, platform) {
  if (platform === "android" || platform === "ios") {
    assert.ok(
      (run.status?.refusedNewWindows?.length ?? 0) > 0 || results.window_open?.outcome === "blocked",
      `${label}: window.open was not refused: handler ${JSON.stringify(run.status?.refusedNewWindows)}, ` +
        `page ${JSON.stringify(results.window_open)}`,
    );
    return;
  }
  const windows = run.nativeWindows;
  const counted = Number.isInteger(windows?.before);
  if (counted) {
    assert.equal(
      windows.after,
      windows.before,
      `${label}: a native window appeared while the app ran: ${JSON.stringify(windows)}`,
    );
  }
  const handlerRefused = run.status?.refusedNewWindows?.some((url) =>
    url.includes("/window-open"),
  );
  const engineRefused = counted && results.window_open?.outcome === "blocked";
  assert.ok(
    handlerRefused || engineRefused,
    `${label}: window.open was not refused: handler ${JSON.stringify(run.status?.refusedNewWindows)}, ` +
      `page ${JSON.stringify(results.window_open)}, windows ${JSON.stringify(windows)}`,
  );
}

/// Wait for the injected main-page probe to write its final report, or fail
/// with the app's stderr when the process exits or the report stops moving.
export async function waitForReport(
  file,
  child,
  stderrText,
  {
    readText = (path) => readFile(path, "utf8"),
    wait = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds)),
    now = Date.now,
    deadlineMs = 300_000,
    onStage = (stage, report) => {
      process.stderr.write(
        `[webxdc] platform probe stage: ${stage} (${report.runId ?? "?"} ${report.href ?? ""})\n`,
      );
    },
  } = {},
) {
  const deadline = now() + deadlineMs;
  let lastStage = null;
  while (now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(
        `the app exited before writing its report: ${String(stderrText()).slice(-4000)}`,
      );
    }
    try {
      const report = JSON.parse(await readText(file));
      if (report.stage !== lastStage) {
        lastStage = report.stage;
        onStage(lastStage, report);
      }
      if (
        report.stage === "finished" ||
        report.stage === "unavailable" ||
        report.stage === "error" ||
        report.stage === "timeout" ||
        report.error !== undefined
      ) {
        return report;
      }
    } catch (error) {
      // A poll can land between the truncate and the write (or while the
      // atomic replace is still finishing); that is "not ready", not fatal.
      const pending =
        error?.code === "ENOENT" ||
        error?.code === "EBUSY" ||
        error?.code === "EPERM" ||
        error instanceof SyntaxError;
      if (!pending) throw error;
    }
    await wait(500);
  }
  throw new Error(
    `the app did not finish its report (last stage ${lastStage}): ` +
      String(stderrText()).slice(-4000),
  );
}
