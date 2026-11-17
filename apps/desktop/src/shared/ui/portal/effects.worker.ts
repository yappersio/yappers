// The one effects worker (design-system 5.3.5), bundled by Vite as a
// separate ES module (`worker: { format: "es" }`). It imports every pack's
// worker draw module, which registers its programs, from the pack folders
// themselves; it holds pictures only, never application data, and idles with
// no timers between messages.

import.meta.glob("../../experiences/*/portal/workerDraw.ts", { eager: true });

import { workerProgram } from "./workerDrawRegistry";
import { createWorkerRuntime, type EffectsWorkerScope } from "./workerRuntime";

const scope = self as unknown as EffectsWorkerScope;
const runtime = createWorkerRuntime(scope, workerProgram);

scope.addEventListener("message", (event) => {
  void runtime.handle(event.data);
});
