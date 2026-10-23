# UI hardening measurements

Use the installed Node/Playwright/Vite tools. No package installation is needed.
Run from `apps/desktop`. Copy the source snapshot completely before starting its
server, and pass `--config vite.config.ts --configLoader runner` explicitly.
Cache and persistent hour profiles must remain inside the UI checkout.

The main preview is 5174. The October 8 frozen baseline is 5175, the isolated
timeline after source is 5177, and portal ownership after source is 5178.
Do not reload or mutate the source of a server with a running hourly session.

```powershell
node e2e/perf/hardening.mjs --port 5175 --out hardening-2026-10-08/before
node e2e/perf/anchor-proof.mjs --port 5177 --out hardening-2026-10-08/anchor
node e2e/perf/hardening-hour.mjs --port 5177 --minutes 60 --label after
node e2e/perf/summarize-hour.mjs <before-report.json> <after-report.json>
```

`ui-cpu.mjs --port <dev preview> --out ui-cpu/<label>` measures the webview's own
CPU per key flow (a long channel's scroll, typing, channel and Space switches,
Settings pages, the backdrop gallery, the voice panel): main-thread task,
script, layout and style time, Profiler commits, long tasks and dropped
frames, and in a second page the components each flow rendered.

`hardening.mjs` uses the public DEV React Profiler and an actual 600-message
timeline. It records scroll, unsent typing, channel/Space navigation and idle
controls. Timing under concurrent QA is not an isolated hardware benchmark.
`anchor-proof.mjs` grades pagination, resize, width/look changes, scaling,
Activity restoration and bottom stick; it does not waive failed anchor checks.

`hardening-hour.mjs` uses real elapsed Node time, an owned persistent browser
profile and minute checkpoints. It never sends the typed draft. Its output is
under `e2e/preview/out/hardening-2026-10-08/hour-<label>/`. A partial or failed
session is not a complete hour. It collects native process private working set,
V8 heap, DOM/listener/document counts, bounded profiler data and heap summaries.
The SVG/HTML summary distinguishes partial sessions and exposes exact values.

`attribution.mjs`, `measure-retention.mjs`, `memory-owner.mjs`, `heap-owners.mjs`,
`image-release-canary.mjs` and `portal-proof.mjs` are separate owned-page
diagnostics. They may clear only their own performance buffers or inject local
measurement counters. They never connect to the hourly browser sessions.
The October 8 raw outputs and failed protocols are retained alongside the final
proof, with their source, configuration and browser limitations in the report.

Raw heap snapshots, Chrome profiles and screenshots are generated evidence,
not repository assets. Keep them in the ignored output/profile folders. Native
Blink image ownership and DEV User Timing retention must be separated from a
claim about production application leaks.
