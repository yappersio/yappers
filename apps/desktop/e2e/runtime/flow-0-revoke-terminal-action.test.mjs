import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const smokeSource = await readFile(
  new URL("../flow-0-product-dom-smoke.mjs", import.meta.url),
  "utf8",
);
const modalSource = await readFile(
  new URL("../../src/features/devices/RevokeModal.tsx", import.meta.url),
  "utf8",
);
const copySource = await readFile(
  new URL("../../src/i18n/catalogs/en/devices.ts", import.meta.url),
  "utf8",
);

assert.match(copySource, /revokeCommittedTitle: "Device authority revoked"/u);
assert.match(
  copySource,
  /revokeCommittedDegradedTitle: "Authority revoked; refresh needs attention"/u,
);
assert.match(modalSource, /className=\{`device-revoke-result/u);
assert.match(modalSource, /role="status"/u);
assert.match(modalSource, /messages\.common\.close/u);

const helperStart = smokeSource.indexOf("async function revokeDeviceVisible(");
const helperEnd = smokeSource.indexOf("async function attemptRevokedAuthoring(", helperStart);
assert.ok(helperStart >= 0 && helperEnd > helperStart, "revoke helper source is missing");
const helper = smokeSource.slice(helperStart, helperEnd);

assert.match(helper, /data-focus-target/u);
assert.match(helper, /assert\.equal\(await row\.count\(\), 1/u);
assert.match(helper, /Device \$\{shortDeviceId\}, generation \$\{generation\}/u);
assert.equal((helper.match(/Revoke this generation/gu) ?? []).length, 1);
assert.match(
  helper,
  /const committedDialog = page\.getByRole\("dialog", \{\s*name: \/\^\(Device authority revoked\|Authority revoked; refresh needs attention\)\$\/u/u,
  "terminal dialog must use its committed accessible name",
);
assert.match(
  helper,
  /const committedResult = committedDialog\.getByRole\("status"\)/u,
  "terminal action must be scoped to the semantic committed result",
);
assert.match(
  helper,
  /committedResult\s*\.getByRole\("heading", \{ name: \/\^\(Device authority revoked\|Authority revoked; refresh needs attention\)\$\/u \}\)\s*\.waitFor/u,
  "exact committed heading must be visible in the committed result",
);
assert.match(
  helper,
  /committedResult\.getByRole\("button", \{ name: "Close", exact: true \}\)\.click/u,
  "visible committed-result Close must terminate presentation",
);
assert.match(helper, /committedDialog\.waitFor\(\{ state: "detached"/u);
assert.match(helper, /document\.querySelector\("\.dialog-backdrop"\) === null/u);
assert.match(helper, /document\.querySelector\('\[aria-modal="true"\]'\) === null/u);
assert.match(helper, /activeElement\.dataset\.focusTarget === expectedFocusTarget/u);
assert.doesNotMatch(helper, /force:\s*true|waitForTimeout|setTimeout|\.remove\(\)/u);

const phaseStart = smokeSource.indexOf('phase = "revoke_a2_and_continue"');
const phaseEnd = smokeSource.indexOf('mark("revoke_a2_and_continue")', phaseStart);
assert.ok(phaseStart >= 0 && phaseEnd > phaseStart, "revoke phase source is missing");
const phase = smokeSource.slice(phaseStart, phaseEnd);
assert.ok(
  phase.indexOf("await revokeDeviceVisible(") <
    phase.indexOf('await openConversation(app("a1").page'),
  "A1 product navigation must follow terminal modal cleanup",
);

process.stdout.write("Flow 0 revoke terminal action contract passed.\n");
