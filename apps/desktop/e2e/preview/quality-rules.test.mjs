import assert from "node:assert/strict";
import { test } from "node:test";
import { assessQuality, contrastRatio } from "./quality-rules.mjs";

const clean = () => ({ missing: [], viewportOverflow: 0, stageColumns: [800], controls: [],
  text: [], paint: [], corners: [], shifts: [] });
test("contrast uses relative luminance, not RGB distance", () => {
  assert.equal(contrastRatio([0, 0, 0], [255, 255, 255]), 21);
  assert.equal(contrastRatio([255, 255, 255], [255, 255, 255]), 1);
});
test("current features and scheme do not require mockup coordinates", () => {
  assert.deepEqual(assessQuality(clean()), []);
});
test("known defects fail independently: phantom column, exposed text, covered control, jump", () => {
  const metrics = clean();
  metrics.stageColumns = [830, 290];
  metrics.text = [{ target: "greeting", fontSize: 20, minimumFont: 12, requiresBacking: true,
    backingAlpha: 0, color: [25, 30, 40], background: null, large: true }];
  metrics.controls = [{ target: "Preview", covered: "file size label", outside: false }];
  metrics.shifts = [{ target: "Disk limit", dx: 0, dy: 66.5 }];
  assert.deepEqual(assessQuality(metrics).map((issue) => issue.rule),
    ["STAGE-GRID", "CONTROL-HIT", "READING-BACKING", "FEEDBACK-SHIFT"]);
});
test("light text on a white active status fails, dark text passes", () => {
  const metrics = clean();
  metrics.text = [{ target: "Voice mode", fontSize: 12, minimumFont: 10, requiresBacking: false,
    backingAlpha: 1, color: [174, 191, 204], background: [255, 255, 255], large: false }];
  assert.equal(assessQuality(metrics)[0]?.rule, "TEXT-CONTRAST");
  metrics.text[0].color = [42, 67, 85];
  assert.deepEqual(assessQuality(metrics), []);
});
test("empty pages and invalid paint ownership cannot produce a green result", () => {
  const metrics = clean();
  metrics.missing = ["channel"];
  metrics.paint = [{ target: "sheet", valid: false, detail: "two physical fills" }];
  assert.deepEqual(assessQuality(metrics).map((issue) => issue.rule), ["STRUCTURE", "PAINT-OWNER"]);
});
test("four participant wrap balances rows without imposing a concept's coordinates", () => {
  const metrics = clean();
  metrics.voiceRows = [3, 1];
  assert.equal(assessQuality(metrics)[0]?.rule, "VOICE-BALANCE");
  for (const rows of [[4], [2, 2], [1, 1, 1, 1]]) {
    metrics.voiceRows = rows;
    assert.deepEqual(assessQuality(metrics), []);
  }
});
