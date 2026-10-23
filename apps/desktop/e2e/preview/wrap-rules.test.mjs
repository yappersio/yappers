import assert from "node:assert/strict";
import { test } from "node:test";

import {
  classifyCandidates,
  controlBelowLabel,
  countByCategory,
  countLines,
  coveredCuts,
  formatDefectList,
  groupDefects,
  parseCaseName,
} from "./wrap-rules.mjs";

const rect = (top, height, width = 40) => ({ top, bottom: top + height, width });

test("rects on one baseline are one line, a second row of text is a second line", () => {
  assert.equal(countLines([rect(10, 18), rect(12, 14), rect(10, 18)]), 1);
  assert.equal(countLines([rect(10, 18), rect(30, 18)]), 2);
  assert.equal(countLines([rect(30, 18), rect(10, 18), rect(50, 18)]), 3);
});

test("collapsed white space and empty rects never count as a line", () => {
  assert.equal(countLines([rect(10, 18), rect(30, 18, 0), rect(50, 0)]), 1);
  assert.equal(countLines([]), 0);
});

test("a smaller inline run inside a line stays on that line", () => {
  assert.equal(countLines([rect(10, 24), rect(16, 12)]), 1);
});

test("a control is below its label only when it starts under the label's bottom edge", () => {
  const label = { top: 10, bottom: 30, left: 0, right: 100 };
  assert.equal(controlBelowLabel(label, { top: 12, bottom: 28, left: 200, right: 240 }), false);
  assert.equal(controlBelowLabel(label, { top: 34, bottom: 60, left: 0, right: 240 }), true);
});

test("a wrapped one-line part, a dropped row control and an unexplained cut are defects", () => {
  const row = {
    type: "row",
    category: "setting-row",
    component: "settings-page/row",
    selector: "div[part=row]",
    text: "Theme",
    width: 340,
    height: 80,
    label: { top: 0, bottom: 20, left: 0, right: 300 },
    control: { top: 28, bottom: 60, left: 0, right: 200 },
  };
  const wrapped = {
    type: "text",
    category: "button",
    component: "button/label",
    selector: "span[part=label]",
    text: "Kaydet ve devam et",
    width: 80,
    height: 40,
    rects: [rect(0, 20), rect(20, 20)],
    cut: false,
    tooltip: false,
    fullName: false,
  };
  const cut = { ...wrapped, category: "name", rects: [rect(0, 20)], cut: true };
  const explained = { ...cut, tooltip: true };
  const defects = classifyCandidates([row, wrapped, cut, explained], 375);
  assert.deepEqual(defects.map((defect) => defect.kind), ["row-drop", "wrap", "cut"]);
  assert.equal(defects[1].lines, 2);
  assert.deepEqual(classifyCandidates([row], 320), [], "below 360 px a row may stack");
});

test("case names read back into look, locale and viewport", () => {
  assert.deepEqual(parseCaseName("default--settings-appearance--pixel-light-dark--tr--x1--320x690"), {
    scenario: "default",
    route: "settings-appearance",
    look: "pixel-light",
    locale: "tr",
    viewport: "320x690",
  });
});

test("defects group by kind, component and selector, the largest group first", () => {
  const entry = (name, selector, text) => ({
    case: name,
    kind: "wrap",
    category: "button",
    component: "button/label",
    selector,
    text,
    size: "80x40",
  });
  const groups = groupDefects([
    entry("a--b--sky-dark-dark--tr--x1--320x690", "span[part=label]", "Kaydet"),
    entry("a--b--sky-dark-dark--en--x1--375x812", "span[part=label]", "Save"),
    entry("c--d--relay-dark-dark--tr--x1--1440x900", "span[part=busy-label]", "Bekle"),
  ]);
  assert.equal(groups.length, 2);
  assert.equal(groups[0].count, 2);
  assert.deepEqual(groups[0].locales, ["en", "tr"]);
  assert.deepEqual(groups[0].viewports, ["320x690", "375x812"]);
  assert.match(formatDefectList(groups), /^## button\/label \(3\)/u);
  assert.deepEqual(countByCategory(groups.map((group) => ({ ...group }))), { "wrap/button": 2 });
});

test("a cut a tooltip covers is listed for review, never as a defect", () => {
  const cut = {
    type: "text",
    category: "title",
    component: "dialog/title",
    selector: "h2[part=title]",
    text: "Use the default relays?",
    width: 200,
    height: 24,
    rects: [rect(0, 24)],
    cut: true,
    tooltip: true,
    fullName: false,
  };
  assert.deepEqual(classifyCandidates([cut], 375), []);
  assert.deepEqual(coveredCuts([cut, { ...cut, cut: false }]).map((entry) => entry.kind), ["cut-covered"]);
});
