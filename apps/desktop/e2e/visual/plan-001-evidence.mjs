import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { launchBundledChromium } from "./compare.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(here, "../..");
const repoRoot = path.resolve(desktopRoot, "../..");
const baselineManifestPath = path.join(here, "visual-baseline-manifest.json");
const evidenceRoot = path.join(
  repoRoot,
  "docs/frontend/phase-07-art-direction/evidence/plan-001-visual-baseline",
);
const evidenceManifestPath = path.join(evidenceRoot, "evidence-manifest.json");
const sourceParentCommit = "8d32e52";
const generatedAt = "2026-07-26";

const sheetGroups = [
  {
    id: "core-routes-messages",
    title: "Core routes + Messages",
    file: "contact-sheet-core-routes-messages.png",
    scenarioIds: [
      "onboarding-welcome",
      "home-ready-attention",
      "people-populated",
      "messages-classic-populated",
      "messages-canvas-one-panel",
      "settings-root",
      "settings-appearance",
      "activity-empty",
      "activity-populated",
      "activity-detail-open",
      "messages-classic-empty",
      "home-ready-calm",
      "people-accepted-row-focused",
      "messages-canvas-four-panels",
      "messages-canvas-sixteen-panels",
    ],
  },
  {
    id: "utility-compact",
    title: "Utility + compact surfaces",
    file: "contact-sheet-utility-compact.png",
    scenarioIds: [
      "utility-friend-request-modal",
      "utility-network-activity-inspector",
      "utility-profile-refresh-feedback",
      "home-compact-640x800",
      "messages-classic-populated-compact-640x800",
      "utility-friend-request-modal-compact",
      "utility-network-activity-sheet-compact",
    ],
  },
  {
    id: "accessibility-modes",
    title: "Accessibility + display modes",
    file: "contact-sheet-accessibility-modes.png",
    scenarioIds: [
      "home-light-compact-density",
      "onboarding-welcome-reduced-motion",
      "utility-network-activity-reduced-transparency",
      "settings-general-forced-colors",
      "settings-appearance-css-root-zoom-200",
    ],
  },
];

const verificationCommands = [
  "node e2e/visual/plan-001-evidence.mjs",
  "npm run check",
  "npm run build:web",
  "npm run test:unit",
  "npm run test:visual",
  "npm run test:ui-shell",
  "powershell -ExecutionPolicy Bypass -File scripts/docs-checks.ps1",
];

function sha256(buffer) {
  return createHash("sha256").update(buffer).digest("hex");
}

function pngDimensions(buffer, label) {
  const signature = "89504e470d0a1a0a";
  if (buffer.length < 24 || buffer.subarray(0, 8).toString("hex") !== signature) {
    throw new Error(`${label} is not a readable PNG`);
  }
  return {
    width: buffer.readUInt32BE(16),
    height: buffer.readUInt32BE(20),
  };
}

function repoRelative(filePath) {
  return path.relative(repoRoot, filePath).replaceAll("\\", "/");
}

function escapeHtml(value) {
  return String(value)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function sheetDimensions(scenarioCount) {
  const width = 1600;
  const rows = Math.ceil(scenarioCount / 3);
  const height = 24 + 88 + 18 + rows * 336 + Math.max(0, rows - 1) * 18 + 24;
  return { width, height };
}

function sheetHtml(group, scenarios, images) {
  const cards = scenarios
    .map((scenario) => {
      const source = images.get(scenario.id).toString("base64");
      const mode = [
        scenario.colorScheme,
        scenario.density,
        scenario.forcedColors ? "forced colors" : null,
        scenario.reducedTransparency ? "reduced transparency" : null,
        scenario.visualScale !== "none" ? scenario.visualScale : null,
      ]
        .filter(Boolean)
        .join(" · ");
      return `
        <article class="card">
          <div class="card-copy">
            <strong>${escapeHtml(scenario.id)}</strong>
            <span>${escapeHtml(scenario.route)} · ${scenario.viewport.width}×${scenario.viewport.height}</span>
          </div>
          <div class="preview">
            <img alt="" src="data:image/png;base64,${source}">
          </div>
          <small>${escapeHtml(mode)}</small>
        </article>`;
    })
    .join("");

  return `<!doctype html>
    <html lang="en">
      <head>
        <meta charset="utf-8">
        <style>
          * { box-sizing: border-box; }
          html, body { margin: 0; width: 100%; min-height: 100%; background: #071619; }
          body {
            padding: 24px;
            color: #e9f2ef;
            font-family: "Segoe UI", Arial, sans-serif;
            -webkit-font-smoothing: antialiased;
          }
          header { height: 88px; display: flex; align-items: flex-start; justify-content: space-between; }
          h1 { margin: 0 0 7px; font-size: 28px; line-height: 1.1; letter-spacing: -0.02em; }
          header p { margin: 0; color: #98aca8; font-size: 14px; }
          header code {
            color: #8fd9cb;
            background: #10272a;
            border: 1px solid #204044;
            border-radius: 7px;
            padding: 7px 9px;
            font: 12px/1.2 Consolas, monospace;
          }
          main { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 18px; }
          .card {
            height: 336px;
            min-width: 0;
            padding: 13px;
            overflow: hidden;
            border: 1px solid #244247;
            border-radius: 12px;
            background: #0d2225;
            box-shadow: 0 10px 28px rgb(0 0 0 / 28%);
          }
          .card-copy { height: 38px; display: flex; flex-direction: column; min-width: 0; }
          strong {
            overflow: hidden;
            color: #d7f1eb;
            font: 600 14px/1.15 Consolas, monospace;
            text-overflow: ellipsis;
            white-space: nowrap;
          }
          .card-copy span {
            margin-top: 4px;
            overflow: hidden;
            color: #8fa6a2;
            font-size: 11px;
            text-overflow: ellipsis;
            white-space: nowrap;
          }
          .preview {
            height: 254px;
            display: flex;
            align-items: center;
            justify-content: center;
            overflow: hidden;
            border: 1px solid #1c3438;
            border-radius: 7px;
            background:
              linear-gradient(45deg, #071416 25%, transparent 25%) 0 0 / 12px 12px,
              linear-gradient(45deg, transparent 75%, #071416 75%) 0 0 / 12px 12px,
              #091a1d;
          }
          img { display: block; width: 100%; height: 100%; object-fit: contain; }
          small {
            display: block;
            margin-top: 7px;
            overflow: hidden;
            color: #7f9894;
            font: 11px/1.2 Consolas, monospace;
            text-overflow: ellipsis;
            white-space: nowrap;
          }
        </style>
      </head>
      <body>
        <header>
          <div>
            <h1>${escapeHtml(group.title)}</h1>
            <p>${scenarios.length} committed baselines · deterministic Plan 001 review sheet</p>
          </div>
          <code>source parent ${sourceParentCommit}</code>
        </header>
        <main>${cards}</main>
      </body>
    </html>`;
}

async function loadBaselineState() {
  const baselineManifestBuffer = await readFile(baselineManifestPath);
  const baselineManifest = JSON.parse(baselineManifestBuffer.toString("utf8"));
  const scenarios = new Map(baselineManifest.scenarios.map((scenario) => [scenario.id, scenario]));
  const images = new Map();

  for (const scenario of baselineManifest.scenarios) {
    const baselinePath = path.resolve(here, scenario.baselinePath);
    images.set(scenario.id, await readFile(baselinePath));
  }

  const grouped = sheetGroups.flatMap((group) => group.scenarioIds);
  const duplicates = grouped.filter((id, index) => grouped.indexOf(id) !== index);
  const missing = baselineManifest.scenarios
    .map((scenario) => scenario.id)
    .filter((id) => !grouped.includes(id));
  const unknown = grouped.filter((id) => !scenarios.has(id));
  if (duplicates.length || missing.length || unknown.length) {
    throw new Error(
      `Contact-sheet coverage mismatch: duplicates=${duplicates.join(",") || "none"}; missing=${missing.join(",") || "none"}; unknown=${unknown.join(",") || "none"}`,
    );
  }

  return { baselineManifest, baselineManifestBuffer, scenarios, images };
}

async function generateContactSheets(state) {
  const { browser } = await launchBundledChromium();
  try {
    for (const group of sheetGroups) {
      const dimensions = sheetDimensions(group.scenarioIds.length);
      const context = await browser.newContext({
        viewport: dimensions,
        deviceScaleFactor: 1,
        locale: "en-US",
        timezoneId: "Europe/Istanbul",
        colorScheme: "dark",
        reducedMotion: "reduce",
      });
      const page = await context.newPage();
      const scenarios = group.scenarioIds.map((id) => state.scenarios.get(id));
      await page.setContent(sheetHtml(group, scenarios, state.images), {
        waitUntil: "load",
      });
      await page.screenshot({
        path: path.join(evidenceRoot, group.file),
        animations: "disabled",
      });
      await context.close();
    }
  } finally {
    await browser.close();
  }
}

async function buildEvidenceManifest(state) {
  const baselines = [];
  for (const scenario of state.baselineManifest.scenarios) {
    const buffer = state.images.get(scenario.id);
    const dimensions = pngDimensions(buffer, scenario.baselinePath);
    const group = sheetGroups.find((candidate) => candidate.scenarioIds.includes(scenario.id));
    baselines.push({
      scenarioId: scenario.id,
      path: repoRelative(path.resolve(here, scenario.baselinePath)),
      sha256: sha256(buffer),
      bytes: buffer.length,
      ...dimensions,
      route: scenario.route,
      fixture: scenario.fixture,
      group: group.id,
    });
  }

  const contactSheets = [];
  for (const group of sheetGroups) {
    const sheetPath = path.join(evidenceRoot, group.file);
    const buffer = await readFile(sheetPath);
    contactSheets.push({
      id: group.id,
      file: repoRelative(sheetPath),
      sha256: sha256(buffer),
      bytes: buffer.length,
      ...pngDimensions(buffer, group.file),
      scenarioIds: group.scenarioIds,
    });
  }

  return {
    schemaVersion: 1,
    package: "plan-001-visual-baseline",
    generatedAt,
    sourceParentCommit,
    baselineManifest: {
      path: repoRelative(baselineManifestPath),
      sha256: sha256(state.baselineManifestBuffer),
      schemaVersion: state.baselineManifest.schemaVersion,
      sourceCommit: state.baselineManifest.sourceCommit,
    },
    environment: state.baselineManifest.environment,
    commands: verificationCommands,
    review: {
      state: "approved_with_listed_follow_ups",
      inspectedBy: ["builder", "main", "reviewer"],
      historicalEvidence: "unchanged",
      proofBoundary: "frontend_rendering_only",
    },
    openGaps: [
      {
        id: "people.accepted_row.long_text_overflow",
        owner: "Plan 007 People regression/polish",
        evidence: ".contact-about at 1280x800: clientWidth 902, scrollWidth 936",
      },
      {
        id: "settings.appearance.browser_zoom_200",
        owner: "Phase 07.8 runtime/accessibility evidence",
        evidence:
          "True 200% browser/WebView2 zoom is unproven; the committed scenario applies CSS root zoom only.",
      },
    ],
    baselines,
    contactSheets,
  };
}

async function writeEvidence() {
  const state = await loadBaselineState();
  await generateContactSheets(state);
  const manifest = await buildEvidenceManifest(state);
  await writeFile(evidenceManifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
  console.log(
    `Wrote ${manifest.baselines.length} baseline records and ${manifest.contactSheets.length} contact sheets.`,
  );
}

function assertEqual(actual, expected, label) {
  if (actual !== expected) {
    throw new Error(`${label} mismatch: expected ${expected}, received ${actual}`);
  }
}

async function validateEvidence() {
  const state = await loadBaselineState();
  const recorded = JSON.parse(await readFile(evidenceManifestPath, "utf8"));
  assertEqual(recorded.schemaVersion, 1, "evidence schema");
  assertEqual(recorded.sourceParentCommit, sourceParentCommit, "source parent");
  assertEqual(recorded.review.state, "approved_with_listed_follow_ups", "review state");
  assertEqual(recorded.review.proofBoundary, "frontend_rendering_only", "proof boundary");
  assertEqual(recorded.baselines.length, state.baselineManifest.scenarios.length, "baseline count");
  assertEqual(recorded.contactSheets.length, sheetGroups.length, "contact-sheet count");
  assertEqual(
    recorded.baselineManifest.path,
    repoRelative(baselineManifestPath),
    "baseline manifest path",
  );
  assertEqual(
    recorded.baselineManifest.sha256,
    sha256(state.baselineManifestBuffer),
    "baseline manifest hash",
  );

  const expectedById = new Map(recorded.baselines.map((entry) => [entry.scenarioId, entry]));
  for (const scenario of state.baselineManifest.scenarios) {
    const entry = expectedById.get(scenario.id);
    if (!entry) {
      throw new Error(`Missing baseline evidence for ${scenario.id}`);
    }
    const buffer = state.images.get(scenario.id);
    const dimensions = pngDimensions(buffer, scenario.baselinePath);
    assertEqual(entry.path, repoRelative(path.resolve(here, scenario.baselinePath)), `${scenario.id} path`);
    assertEqual(entry.sha256, sha256(buffer), `${scenario.id} hash`);
    assertEqual(entry.bytes, buffer.length, `${scenario.id} bytes`);
    assertEqual(entry.width, dimensions.width, `${scenario.id} width`);
    assertEqual(entry.height, dimensions.height, `${scenario.id} height`);
  }

  for (const group of sheetGroups) {
    const entry = recorded.contactSheets.find((candidate) => candidate.id === group.id);
    if (!entry) {
      throw new Error(`Missing contact-sheet evidence for ${group.id}`);
    }
    assertEqual(JSON.stringify(entry.scenarioIds), JSON.stringify(group.scenarioIds), `${group.id} coverage`);
    const sheetPath = path.join(evidenceRoot, group.file);
    const buffer = await readFile(sheetPath);
    const dimensions = pngDimensions(buffer, group.file);
    assertEqual(entry.file, repoRelative(sheetPath), `${group.id} path`);
    assertEqual(entry.sha256, sha256(buffer), `${group.id} hash`);
    assertEqual(entry.bytes, buffer.length, `${group.id} bytes`);
    assertEqual(entry.width, dimensions.width, `${group.id} width`);
    assertEqual(entry.height, dimensions.height, `${group.id} height`);
  }

  console.log(
    `Validated ${recorded.baselines.length} baselines and ${recorded.contactSheets.length} contact sheets against source ${recorded.sourceParentCommit}.`,
  );
}

if (process.argv.includes("--write")) {
  await writeEvidence();
} else {
  await validateEvidence();
}
