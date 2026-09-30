import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

// A source-level contract between the flow 0 smoke's revoke helper and the device panel it drives:
// the panel asks through the shared confirmation and, once it is confirmed, shows a toast. The
// smoke's labels must be the catalog's, the helper must wait for the confirmation to leave, and
// A1's product navigation may follow only after that.

const source = (path) => readFile(new URL(path, import.meta.url), "utf8");

const smokeSource = await source("../flow-0-product-dom-smoke.mjs");
const inspectorSource = await source("../../src/features/devices/DeviceInspector.tsx");
const requestSource = await source("../../src/features/devices/deviceRevoke.ts");
const modelSource = await source("../../src/features/devices/deviceModel.ts");
const copySource = await source("../../src/i18n/catalogs/en/devices.ts");

assert.match(copySource, /revokeDevice: "Revoke device"/u);
assert.match(copySource, /revoked: "Device revoked"/u);
assert.match(copySource, /revokeConfirmTitle: \(name: string\) => `Revoke \$\{name\}\?`/u);
assert.match(copySource, /deviceName: \(shortDeviceId: string\) => `Device \$\{shortDeviceId\}`/u);
assert.match(modelSource, /DEVICE_LABEL_LENGTH = 7;/u);

assert.match(requestSource, /confirmLabel: text\.revokeDevice/u);
assert.match(requestSource, /tone: "danger"/u);
assert.match(inspectorSource, /await confirm\(\s*deviceRevokeRequest\(/u);
assert.match(inspectorSource, /toast\.show\(\{ tone: "positive", title: text\.revoked \}\)/u);

const helperStart = smokeSource.indexOf("async function revokeDeviceVisible(");
const helperEnd = smokeSource.indexOf("async function attemptRevokedAuthoring(", helperStart);
assert.ok(helperStart >= 0 && helperEnd > helperStart, "revoke helper source is missing");
const helper = smokeSource.slice(helperStart, helperEnd);

assert.match(helper, /data-focus-target/u);
assert.match(helper, /assert\.equal\(await row\.count\(\), 1/u);
assert.equal(
  (helper.match(/getByRole\("button", \{ name: "Revoke device", exact: true \}\)/gu) ?? []).length,
  2,
  "the helper presses Revoke device in the panel, then in the confirmation",
);
assert.match(
  helper,
  /const confirmation = page\.getByRole\("alertdialog", \{\s*name: `Revoke Device \$\{deviceId\.slice\(0, 7\)\}\?`,\s*exact: true,\s*\}\);/u,
  "the confirmation must be found by its question",
);
assert.match(
  helper,
  /confirmation\.getByRole\("button", \{ name: "Revoke device", exact: true \}\)\.click\(\)/u,
  "the confirming press must be scoped to the confirmation",
);
assert.match(helper, /confirmation\.waitFor\(\{ state: "detached"/u);
assert.match(helper, /getByText\("Device revoked", \{ exact: true \}\)\.waitFor/u);
assert.match(helper, /document\.querySelector\('\[aria-modal="true"\]'\) === null/u);
assert.match(helper, /document\.body\.inert === false/u);
assert.doesNotMatch(helper, /force:\s*true|waitForTimeout|setTimeout|\.remove\(\)/u);

const phaseStart = smokeSource.indexOf('phase = "revoke_a2_and_continue"');
const phaseEnd = smokeSource.indexOf('mark("revoke_a2_and_continue")', phaseStart);
assert.ok(phaseStart >= 0 && phaseEnd > phaseStart, "revoke phase source is missing");
const phase = smokeSource.slice(phaseStart, phaseEnd);
assert.ok(
  phase.indexOf("await revokeDeviceVisible(") <
    phase.indexOf('await openConversation(app("a1").page'),
  "A1 product navigation must follow the confirmation's cleanup",
);

process.stdout.write("Flow 0 revoke terminal action contract passed.\n");
