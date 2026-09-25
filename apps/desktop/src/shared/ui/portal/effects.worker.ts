// The one effects worker (design-system 5.3.5), bundled by Vite as a
// separate ES module (`worker: { format: "es" }`). It statically imports the
// six packs' worker draw modules, which register their programs, and hands
// every message to the runtime. It holds pictures only, never application
// data, and idles with no timers between messages.

import "../../experiences/sky/portal/workerDraw";
import "../../experiences/night/portal/workerDraw";
import "../../experiences/lens/portal/workerDraw";
import "../../experiences/horizon/portal/workerDraw";
import "../../experiences/pixel/portal/workerDraw";
import "../../experiences/relay/portal/workerDraw";

import { workerProgram } from "./workerDrawRegistry";
import { createWorkerRuntime, type EffectsWorkerScope } from "./workerRuntime";

const scope = self as unknown as EffectsWorkerScope;
const runtime = createWorkerRuntime(scope, workerProgram);

scope.addEventListener("message", (event) => {
  void runtime.handle(event.data);
});
