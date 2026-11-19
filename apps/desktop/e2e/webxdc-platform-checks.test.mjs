import assert from "node:assert/strict";
import test from "node:test";

import { assertPlatformRunStatus } from "./webxdc-platform-checks.mjs";

function healthyRun(overrides = {}) {
  return {
    opened: {
      open: true,
      available: true,
      inPrivate: true,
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
