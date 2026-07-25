import type { CSSProperties } from "react";

import type { AppearanceConfig } from "../../../state/layout/appearanceSchema";

export function appearancePresentation(appearance: AppearanceConfig): {
  style: CSSProperties;
  material: AppearanceConfig["material"];
  background: string;
  frameTint: AppearanceConfig["frameTint"];
  incomingSurface: AppearanceConfig["incomingBubbleSurface"];
  outgoingSurface: AppearanceConfig["outgoingBubbleSurface"];
} {
  return {
    style: {
      "--messages-surface-opacity-percent": `${appearance.surfaceOpacity * 100}%`,
      "--messages-frame-strength-percent": `${appearance.frameStrength * 100}%`,
      "--messages-panel-radius": `${appearance.panelRadius}px`,
      "--messages-bubble-radius": `${appearance.bubbleRadius}px`,
    } as CSSProperties,
    material: appearance.material,
    background:
      appearance.background.kind === "safe-color"
        ? appearance.background.token
        : appearance.background.kind,
    frameTint: appearance.frameTint,
    incomingSurface: appearance.incomingBubbleSurface,
    outgoingSurface: appearance.outgoingBubbleSurface,
  };
}
