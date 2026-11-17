// The pre-paint appearance script (design-system 2.4): one small template,
// with the look list injected from the pack manifests. Served in dev and
// emitted in a build, so no second hand-kept look list exists.

import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));

export const BOOT_LOOK_IDS_TOKEN = "__HUB_LOOK_IDS__";
export const BOOT_APPEARANCE_TEMPLATE = readFileSync(
  path.join(here, "boot-appearance.template.js"),
  "utf8",
);

/** The template with its one generated value filled in. */
export function renderBootAppearance(source, lookIds) {
  if (!source.includes(BOOT_LOOK_IDS_TOKEN)) throw new Error("boot appearance template has no look-id token");
  return source.replace(BOOT_LOOK_IDS_TOKEN, JSON.stringify(lookIds));
}

export function bootAppearancePlugin(lookIds) {
  const source = renderBootAppearance(BOOT_APPEARANCE_TEMPLATE, lookIds);
  return {
    name: "yappers-boot-appearance",
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        if ((request.url ?? "").split("?")[0] !== "/boot-appearance.js") { next(); return; }
        response.setHeader("Content-Type", "text/javascript; charset=utf-8");
        response.setHeader("Cache-Control", "no-store");
        response.end(source);
      });
    },
    generateBundle() {
      this.emitFile({ type: "asset", fileName: "boot-appearance.js", source });
    },
  };
}
